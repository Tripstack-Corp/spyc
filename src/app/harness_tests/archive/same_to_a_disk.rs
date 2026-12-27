//! Files whose names some disks take for one: they differ only by case, or by how
//! an accent is composed. Each has a place of its own in the staging tree, and so
//! keeps its own bytes whatever the disk.
//!
//! Where the disk minds both, the places say it. On a Mac's the bytes do too.

use super::copying::run_to;
use super::put_again::{copy_in, members, remove};
use super::replaced::{NAMES, entered, opened};
use super::resaved::{SAVED, badge, text, write_back};
use super::*;
use crate::app::file_ops::FileOp;
use crate::app::inventory_ops::{InventoryOp, YankSource};
use crate::archive::given::folded;

/// `é` as one character, and as `e` with its accent after it.
const ONE: &str = "caf\u{e9}.txt";
const TWO: &str = "cafe\u{301}.txt";

fn each(check: impl Fn(&mut App, &Path, &str)) {
    for name in NAMES {
        entered(name, false, |app, archive, _| check(app, archive, name));
    }
}

/// A file `name` holding `body`, in the folder `folder` beside the archive.
fn outside(archive: &Path, folder: &str, name: &str, body: &str) -> PathBuf {
    let folder = archive.with_file_name(folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(name), body).unwrap();
    folder.join(name)
}

/// Each of `files` is a member with its own text, at a place no disk takes for
/// another's.
fn apart(app: &App, archive: &Path, files: &[(&str, &str)], how: &str) {
    let mount = app.state.mounts.get(archive).expect("mounted");
    let mut places = std::collections::HashMap::new();
    for (name, body) in files {
        let at = mount.bytes_at(&archive.join(name)).expect("a member");
        let rel = at.strip_prefix(&mount.staging_root).unwrap().to_path_buf();
        let had = places.insert(folded(&rel), name);
        assert_eq!(had, None, "{how}: {name} at {}", rel.display());
        assert_eq!(text(app, archive, name), *body, "{how}: {name}");
    }
}

/// The archive written has `files`, and `b.txt` and `c.txt` as they were.
fn written(app: &mut App, archive: &Path, files: &[(&str, &str)], how: &str) {
    write_back(app);
    let mut all: Vec<(String, String)> = files
        .iter()
        .chain(&[("b.txt", "original b\n"), ("c.txt", "original c\n")])
        .map(|(name, body)| (name.to_string(), body.to_string()))
        .collect();
    all.sort();
    assert_eq!(members(app, archive), all, "{how}, written");
    assert_eq!(badge(app, archive), "", "{how}, written");
}

fn put(app: &mut App, archive: &Path, sources: Vec<PathBuf>) {
    let sources = sources.into_iter().map(YankSource::plain).collect();
    settle(app, vec![Effect::Inventory(InventoryOp::Yank { sources })]);
    let ids: Vec<_> = app.state.inventory.items().map(|i| i.id.clone()).collect();
    app.state.inventory.picks.extend(ids);
    app.state.change_dir(archive, None, None, "cd");
    let effects = app.put_inventory_to_cwd();
    settle(app, effects);
}

const ALL: &[(&str, &str)] = &[
    ("a.txt", "original a\n"),
    ("A.txt", SAVED),
    ("k.txt", "the first\n"),
    ("K.txt", "the second\n"),
    (ONE, "composed\n"),
    (TWO, "in two\n"),
];

/// Where each of [`ALL`] that isn't a member yet is, outside the archive.
fn all_outside(archive: &Path) -> Vec<PathBuf> {
    (ALL.iter().enumerate().skip(1))
        .map(|(i, (name, body))| outside(archive, &format!("from-{i}"), name, body))
        .collect()
}

#[test]
fn a_file_copied_in_leaves_the_one_a_disk_takes_it_for() {
    each(|app, archive, how| {
        let _ = opened(app, archive, "a.txt");
        for from in all_outside(archive) {
            copy_in(app, from, archive.to_path_buf());
        }
        apart(app, archive, ALL, how);
        written(app, archive, ALL, how);
    });
}

#[test]
fn files_copied_in_together_leave_each_other() {
    each(|app, archive, how| {
        let _ = opened(app, archive, "a.txt");
        let (paths, dest) = (all_outside(archive), archive.to_path_buf());
        settle(app, vec![Effect::FileOp(FileOp::Copy { paths, dest })]);
        apart(app, archive, ALL, how);
        written(app, archive, ALL, how);
    });
}

#[test]
fn files_put_in_from_the_inventory_leave_each_other() {
    each(|app, archive, how| {
        let _ = opened(app, archive, "a.txt");
        put(app, archive, all_outside(archive));
        apart(app, archive, ALL, how);
        written(app, archive, ALL, how);
    });
}

/// One not opened before is extracted once the other is there.
#[test]
fn a_member_opened_after_a_file_was_copied_in_has_its_own_bytes() {
    each(|app, archive, how| {
        let from = outside(archive, "from", "A.txt", SAVED);
        copy_in(app, from, archive.to_path_buf());
        let _ = opened(app, archive, "a.txt");
        apart(app, archive, &ALL[..2], how);
    });
}

/// `c` with a new name typed.
#[test]
fn a_file_copied_to_a_new_name_leaves_the_one_a_disk_takes_it_for() {
    each(|app, archive, how| {
        let _ = opened(app, archive, "a.txt");
        app.view.project_mut().pager = None;
        let from = outside(archive, "from", "other.txt", SAVED);
        app.state
            .change_dir(from.parent().unwrap(), None, None, "cd");
        app.state.focus_on_path(&from);
        run_to(app, "c", &archive.join("A.txt").display().to_string());
        apart(app, archive, &ALL[..2], how);
        written(app, archive, &ALL[..2], how);
    });
}

/// Copied in again, removed and discarded, each is the one file it names.
#[test]
fn what_is_done_to_one_leaves_the_other() {
    each(|app, archive, how| {
        for (folder, name, body) in [
            ("one", "k.txt", "the first\n"),
            ("two", "K.txt", SAVED),
            ("two", "K.txt", "the second\n"),
        ] {
            let from = outside(archive, folder, name, body);
            copy_in(app, from, archive.to_path_buf());
        }
        assert_eq!(badge(app, archive), "+2", "{how}: {:?}", app.flash_text());
        apart(app, archive, &ALL[2..4], how);
        remove(app, archive, "K.txt");
        assert_eq!(badge(app, archive), "+1", "{how}");
        assert_eq!(text(app, archive, "k.txt"), "the first\n", "{how}");

        let from = outside(archive, "two", "K.txt", "the second\n");
        copy_in(app, from, archive.to_path_buf());
        apart(app, archive, &ALL[2..4], how);
        let mount = app.state.mounts.get(archive).unwrap();
        let of = |name: &str| mount.bytes_at(&archive.join(name)).unwrap();
        let were = [of("k.txt"), of("K.txt")];
        drop(app.cmd_archive("discard"));
        assert_eq!(were.map(|at| at.exists()), [false; 2], "{how}");
    });
}

/// An agent reads the one it names through spyc's own tool.
#[test]
fn the_context_says_where_each_is() {
    entered("pkg.zip", false, |app, archive, _| {
        for (folder, (name, body)) in ["one", "two"].iter().zip(&ALL[2..4]) {
            let from = outside(archive, folder, name, body);
            copy_in(app, from, archive.to_path_buf());
        }
        let mounts = app.snapshot_context().archive_mounts;
        let at = |name: &str| {
            let apart = mounts[0].apart.iter().find(|(inner, _)| inner == name);
            let rel = apart.map_or_else(|| PathBuf::from(name), |(_, rel)| rel.clone());
            std::fs::read_to_string(mounts[0].staging.join(rel)).unwrap()
        };
        assert_eq!(at("k.txt"), "the first\n");
        assert_eq!(at("K.txt"), "the second\n");
    });
}

/// A yes lets go what the file is where it is kept, which the list that outlives
/// spyc says: one saved since is no part of it.
#[test]
fn a_file_kept_apart_is_looked_at_and_listed_where_it_is() {
    entered("pkg.zip", false, |app, archive, _| {
        for (folder, (name, body)) in ["one", "two"].iter().zip(&ALL[2..4]) {
            let from = outside(archive, folder, name, body);
            copy_in(app, from, archive.to_path_buf());
        }
        let mount = app.state.mounts.get(archive).unwrap();
        let (root, rel) = (mount.staging_root.clone(), mount.place_of("K.txt"));
        assert_ne!(rel, Path::new("K.txt"), "premise: it is apart");
        let named = app.unwritten_named();
        std::fs::write(root.join(&rel), "saved after the question\n").unwrap();
        assert_ne!(app.unwritten_named(), named, "the save was let go too");
        app.settle_unwritten_notes();
        let list = std::fs::read_to_string(format!("{}.changed", root.display())).unwrap();
        assert!(list.contains(&format!("(in {})", rel.display())), "{list}");
    });
}
