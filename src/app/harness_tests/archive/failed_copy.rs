//! A copy into an archive that fails, or that the user takes back while it
//! runs: what it didn't bring isn't pending. One of a FIFO fails, as an archive
//! takes files only.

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

/// Copy `paths`, one of them a FIFO, into the archive as its worker does, and do
/// `meanwhile` once that has started, with nothing brought yet.
fn fails(app: &mut App, archive: &Path, paths: Vec<PathBuf>, meanwhile: impl FnOnce(&mut App)) {
    let dest = archive.to_path_buf();
    let op = Effect::FileOp(FileOp::Copy { paths, dest });
    let Some(Effect::FileOp(op)) = screened(app, op) else {
        panic!("not copied: {:?}", app.flash_text());
    };
    let (work, _) = app.file_work(op);
    meanwhile(app);
    app.runtime.file_results.land(work());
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
            held,
            outside(archive, "three.txt"),
        ];
        fails(app, archive, paths, |_| {});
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

/// An archive holds no pipe, and a write would wait to read one.
#[test]
fn a_pipe_is_refused_by_what_it_is() {
    each(|app, archive, how| {
        let pipe = fifo(archive, FIFO);
        let mut both = std::fs::File::options();
        let _open = both.read(true).write(true).open(&pipe).unwrap();
        let (copy, files) = started_of(app, archive, pipe);
        let why = copy.copy(&files, &mut Vec::new()).unwrap_err();
        assert!(why.contains("a named pipe"), "{how}: {why}");
        assert!(!in_staging(app, archive, FIFO), "{how}");
    });
}

/// Two files of one name, from two folders, have one place there: the second went over
/// the first, and both were counted.
#[test]
fn two_files_of_one_name_are_refused_and_none_is_pending() {
    each(|app, archive, how| {
        let [one, two] = ["one", "two"].map(|folder| {
            let folder = archive.with_file_name(folder);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("same.txt"), NEW).unwrap();
            folder.join("same.txt")
        });
        let went = app.screen_archive_effect(Effect::FileOp(FileOp::Copy {
            paths: vec![outside(archive, "k.txt"), one, two],
            dest: archive.to_path_buf(),
        }));
        assert!(went.is_none(), "{how}");
        let said = app.flash_text().unwrap_or_default();
        assert!(said.contains("have one name"), "{how}: {said}");
        assert_eq!(badge(app, archive), "", "{how}");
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
            fails(app, archive, vec![held], |_| {});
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
            let op = screened(app, Effect::FileOp(op));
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
        fails(app, archive, vec![held], |app| {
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
        fails(app, archive, vec![held], |app| {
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
    started_of(app, archive, outside(archive, "k.txt"))
}

fn started_of(app: &mut App, archive: &Path, from: PathBuf) -> (CopyIn, [(PathBuf, PathBuf); 1]) {
    let op = Effect::FileOp(FileOp::Copy {
        paths: vec![from.clone()],
        dest: archive.to_path_buf(),
    });
    assert!(screened(app, op).is_some(), "copied");
    let name = from.file_name().unwrap();
    let mount = app.state.mounts.get(archive).unwrap();
    let at = mount.bytes_at(&archive.join(name)).expect("pending");
    let dest = at.parent().unwrap();
    let copy = app.copy_in(dest, || vec![at.clone()]).expect("in it");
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
            assert_eq!(copy.copy(&files, &mut Vec::new()), Ok(()), "{name}");
            drop(copy);
            app.settle_copies_in();
            assert_eq!(badge(app, archive), "", "{name}");
            assert!(!in_staging(app, archive, "k.txt"), "{name}");
        });
    }
}

/// As from a disk that doesn't answer: its copy never ends.
#[test]
fn a_file_taken_back_while_it_is_copied_holds_up_no_write() {
    each(|app, archive, name| {
        app.state.change_dir(archive, None, None, "cd");
        remove(app, archive, "b.txt");
        let (copy, _) = started(app, archive);
        assert!(app.cmd_archive("write").is_empty(), "{name}: premise");
        remove(app, archive, "k.txt");
        write_back(app);
        assert_eq!(badge(app, archive), "", "{name}");
        assert!(!in_staging(app, archive, "k.txt"), "{name}");
        drop(copy);
    });
}

#[test]
fn an_archive_closed_while_a_file_is_copied_gets_no_folder_back() {
    each(|app, archive, how| {
        let (copy, files) = started(app, archive);
        let staging = app.state.mounts.remove(archive).expect("mounted");
        std::fs::remove_dir_all(&staging).unwrap();
        assert!(copy.copy(&files, &mut Vec::new()).is_err(), "{how}");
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

/// No thread to be had for its worker: it never begins, and the archive can be
/// written and copied into again.
#[test]
fn a_copy_no_thread_could_be_had_for_leaves_nothing_pending() {
    each(|app, archive, how| {
        let from = outside(archive, "k.txt");
        let op = Effect::FileOp(FileOp::Copy {
            paths: vec![from.clone()],
            dest: archive.to_path_buf(),
        });
        let Some(Effect::FileOp(op)) = screened(app, op) else {
            panic!("not copied: {:?}", app.flash_text());
        };
        crate::app::landing::tests::with_no_threads(|| app.spawn_file_op(op));
        app.apply_file_outcomes();
        assert_eq!(badge(app, archive), "", "{how}: {:?}", app.flash_text());
        copy_in(app, from, archive.to_path_buf());
        write_back(app);
        assert_eq!(badge(app, archive), "", "{how}");
        assert_eq!(text(app, archive, "k.txt"), NEW, "{how}");
    });
}

/// Two copies of one name at once, and the first to end brought nothing.
#[test]
fn a_copy_that_fails_while_another_of_that_name_runs_leaves_it_pending() {
    each(|app, archive, how| {
        let (first, _) = started(app, archive);
        let (second, files) = started(app, archive);
        drop(first);
        app.settle_copies_in();
        assert_eq!(badge(app, archive), "+1", "{how}, one still runs");
        assert_eq!(second.copy(&files, &mut Vec::new()), Ok(()), "{how}");
        drop(second);
        app.settle_copies_in();
        assert_eq!(badge(app, archive), "+1", "{how}");
        assert_eq!(text(app, archive, "k.txt"), NEW, "{how}");
    });
}

/// The file taken back was of an older copy, which ends after the newer one.
#[test]
fn a_copy_taken_back_doesnt_go_over_the_file_copied_in_again() {
    each(|app, archive, how| {
        let (old, files) = started(app, archive);
        remove(app, archive, "k.txt");
        let (new, _) = started(app, archive);
        assert_eq!(new.copy(&files, &mut Vec::new()), Ok(()), "{how}");
        std::fs::write(&files[0].0, "of the older copy\n").unwrap();
        assert_eq!(old.copy(&files, &mut Vec::new()), Ok(()), "{how}");
        drop((old, new));
        app.settle_copies_in();
        assert_eq!(badge(app, archive), "+1", "{how}");
        assert_eq!(text(app, archive, "k.txt"), NEW, "{how}");
    });
}

/// A file `K.txt` in a folder of its own beside the archive, holding [`SAVED`].
fn upper(archive: &Path) -> PathBuf {
    let folder = archive.with_file_name("upper");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("K.txt"), SAVED).unwrap();
    folder.join("K.txt")
}

/// A copy of `K.txt` fails beside `k.txt`, brought in before it or by the same
/// copy, and one of `A.txt` beside the member `a.txt`, read before. On a disk that
/// ignores case the other file is found at its name.
#[test]
fn a_file_named_as_another_but_for_case_that_didnt_arrive_isnt_pending() {
    each(|app, archive, how| {
        let member = opened(app, archive, "a.txt");
        let held = fifo(archive, "A.txt");
        fails(app, archive, vec![held], |_| {});
        assert_eq!(badge(app, archive), "", "{how}, beside a member");
        assert_eq!(std::fs::read_to_string(member).unwrap(), "original a\n");

        let held = fifo(archive, "K.txt");
        let both = vec![outside(archive, "k.txt"), held.clone()];
        fails(app, archive, both, |_| {});
        assert_eq!(badge(app, archive), "+1", "{how}, in one copy");
        assert_eq!(text(app, archive, "k.txt"), NEW, "{how}");

        fails(app, archive, vec![held], |_| {});
        assert_eq!(badge(app, archive), "+1", "{how}, brought in before");
        write_back(app);
        assert_eq!(badge(app, archive), "", "{how}");
        let mount = app.state.mounts.get(archive).unwrap();
        assert!(mount.index.get("k.txt").is_some(), "{how}");
        assert!(mount.index.get("K.txt").is_none(), "{how}");
    });
}

/// One that arrived stays, though a later copy of it fails.
#[test]
fn a_file_named_as_another_but_for_case_that_arrived_stays_pending() {
    each(|app, archive, how| {
        copy_in(app, outside(archive, "k.txt"), archive.to_path_buf());
        let copy = Effect::FileOp(FileOp::Copy {
            paths: vec![upper(archive)],
            dest: archive.to_path_buf(),
        });
        let Some(Effect::FileOp(op)) = app.screen_archive_effect(copy) else {
            panic!("not copied: {:?}", app.flash_text());
        };
        app.spawn_file_op(op);
        app.runtime.file_results.wait_for_one();
        app.apply_file_outcomes();
        assert_eq!(badge(app, archive), "+2", "{how}");
        let held = fifo(archive, "K.txt");
        fails(app, archive, vec![held], |_| {});
        assert_eq!(badge(app, archive), "+2", "{how}, after one that failed");
        assert_eq!(text(app, archive, "K.txt"), SAVED, "{how}");
    });
}

/// Two copies of `K.txt` at once beside `k.txt`: the one that arrived counts, the
/// other settled along with it or after it.
#[test]
fn a_file_named_as_another_but_for_case_that_one_of_two_copies_brought_is_pending() {
    each(|app, archive, how| {
        for together in [true, false] {
            copy_in(app, outside(archive, "k.txt"), archive.to_path_buf());
            let (brings, files) = started_of(app, archive, upper(archive));
            let (fails, _) = started_of(app, archive, upper(archive));
            assert_eq!(brings.copy(&files, &mut Vec::new()), Ok(()), "{how}");
            drop(brings);
            if !together {
                app.settle_copies_in();
            }
            drop(fails);
            app.settle_copies_in();
            assert_eq!(badge(app, archive), "+2", "{how}, together {together}");
            drop(app.cmd_archive("discard"));
            assert_eq!(badge(app, archive), "", "{how}");
        }
    });
}

/// A copy over the member `a.txt` fails beside `A.txt`, brought in before: that is
/// no change to the member.
#[test]
fn a_member_isnt_changed_by_a_file_named_as_it_but_for_case() {
    each(|app, archive, how| {
        let folder = archive.with_file_name("upper");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("A.txt"), SAVED).unwrap();
        copy_in(app, folder.join("A.txt"), archive.to_path_buf());
        assert_eq!(badge(app, archive), "+1", "{how}, brought in");
        let held = fifo(archive, "a.txt");
        fails(app, archive, vec![held], |_| {});
        assert_eq!(badge(app, archive), "+1", "{how}");
        let _ = opened(app, archive, "a.txt");
        assert_eq!(text(app, archive, "a.txt"), "original a\n", "{how}");
        assert_eq!(text(app, archive, "A.txt"), SAVED, "{how}");
    });
}

/// `p` of every file in `sources` into the archive, on its worker's code.
fn put_all(app: &mut App, archive: &Path, sources: Vec<PathBuf>) {
    use crate::app::inventory_ops::{InventoryOp, YankSource};
    let count = sources.len();
    let sources = sources.into_iter().map(YankSource::plain).collect();
    settle(app, vec![Effect::Inventory(InventoryOp::Yank { sources })]);
    let ids: Vec<_> = app.state.inventory.items().map(|i| i.id.clone()).collect();
    assert_eq!(ids.len(), count, "yanked");
    let put = Effect::Inventory(InventoryOp::put(archive.to_path_buf(), ids));
    let Some(Effect::Inventory(op)) = app.screen_archive_effect(put) else {
        panic!("not put: {:?}", app.flash_text());
    };
    let outcome = app.inventory_work(op)();
    app.file_inventory_outcome(outcome);
    app.apply_inventory_outcomes();
}

/// `p` of `K.txt` beside `k.txt`, brought in before: each is there.
#[test]
fn an_item_named_as_a_file_brought_in_but_for_case_is_put_beside_it() {
    each(|app, archive, how| {
        copy_in(app, outside(archive, "k.txt"), archive.to_path_buf());
        put_all(app, archive, vec![upper(archive)]);
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "+2", "{how}: {said}");
        assert_eq!(text(app, archive, "k.txt"), NEW, "{how}");
        assert_eq!(text(app, archive, "K.txt"), SAVED, "{how}");
    });
}

/// `p` of two items whose names differ only by case.
#[test]
fn two_items_named_the_same_but_for_case_are_both_put() {
    each(|app, archive, how| {
        put_all(
            app,
            archive,
            vec![outside(archive, "k.txt"), upper(archive)],
        );
        let said = app.flash_text().unwrap_or_default().to_string();
        assert_eq!(badge(app, archive), "+2", "{how}: {said}");
        assert_eq!(text(app, archive, "k.txt"), NEW, "{how}");
        assert_eq!(text(app, archive, "K.txt"), SAVED, "{how}");
    });
}

/// Finder's Locked: an archive has no such flag, and the member goes on to be saved
/// and brought in again.
#[cfg(target_os = "macos")]
#[test]
fn a_locked_file_is_brought_in_unlocked() {
    use std::os::macos::fs::MetadataExt as _;
    let chflags = |flag: &str, at: &Path| {
        let done = std::process::Command::new(crate::fork_lock::tool("chflags"))
            .arg(flag)
            .arg(at)
            .fork_status();
        assert!(done.unwrap().success(), "chflags {flag}");
    };
    each(|app, archive, how| {
        let locked = outside(archive, "locked.txt");
        for _ in 0..2 {
            chflags("uchg", &locked);
            let (copy, files) = started_of(app, archive, locked.clone());
            let copied = copy.copy(&files, &mut Vec::new());
            drop(copy);
            // For the test's folder to be removed, whatever came of it.
            chflags("nouchg", &locked);
            let at = &files[0].1;
            let flags = std::fs::symlink_metadata(at).map(|m| m.st_flags()).ok();
            assert_eq!((copied, flags), (Ok(()), Some(0)), "{how}");
            assert_eq!(std::fs::read_to_string(at).unwrap(), NEW, "{how}");
        }
    });
}
