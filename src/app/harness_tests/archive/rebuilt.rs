//! A member spyc hasn't extracted yet, of an archive another program rebuilt
//! since spyc listed it (#2554). The list names each member's place in the old
//! file, so a read by it would give another member's contents.

use super::replaced::{Members, NAMES, OPENED, entered, opened, packed, replace};
use super::*;
use std::os::unix::fs::MetadataExt as _;

/// The archive in another order: `c.txt` is where `a.txt` was.
const REBUILT: Members = &[
    ("c.txt", "original c\n"),
    ("b.txt", "original b\n"),
    ("a.txt", "original a\n"),
];

/// Write `bytes` over `path` in place, its modification time put back: only
/// its change time tells.
fn rewrite(path: &Path, bytes: &[u8]) {
    let was = std::fs::metadata(path).unwrap();
    let ctime = |md: &std::fs::Metadata| (md.ctime(), md.ctime_nsec());
    // A kernel's clock for these can stand still for some milliseconds.
    while ctime(&std::fs::metadata(path).unwrap()) == ctime(&was) {
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(was.modified().unwrap()).unwrap();
    }
}

/// `check` for each format, nested and not, with the archive rebuilt since it
/// was entered: renamed into place, and rewritten in place.
fn each_rebuilt(check: impl Fn(&mut App, &Path, &str)) {
    for nested in [false, true] {
        for name in NAMES {
            for in_place in [false, true] {
                entered(name, nested, |app, archive, source| {
                    let theirs = packed(name, REBUILT);
                    if in_place {
                        rewrite(source, &theirs);
                    } else {
                        replace(source, &theirs, true);
                    }
                    let how = format!("{name}, nested {nested}, in place {in_place}");
                    check(app, archive, &how);
                });
            }
        }
    }
}

/// `c.txt` read as `got`: its own text, or spyc said what happened and what
/// to do. A compressed tar was extracted as it was listed.
fn its_own_or_refused(app: &App, got: Option<String>, how: &str) {
    let said = app.flash_text().unwrap_or_default();
    match got {
        Some(text) => assert_eq!(text, "original c\n", "{how}: {said:?}"),
        None => assert!(
            !how.contains(".tar.")
                && said.contains("changed on disk")
                && said.contains(":archive unmount"),
            "{how}: it doesn't say what to do: {said:?}"
        ),
    }
}

#[test]
fn a_member_opened_from_a_rebuilt_archive_is_its_own_or_refused() {
    each_rebuilt(|app, archive, how| {
        let copy = opened(app, archive, "c.txt");
        its_own_or_refused(app, std::fs::read_to_string(copy).ok(), how);
    });
}

#[test]
fn a_member_copied_out_of_a_rebuilt_archive_is_its_own_or_refused() {
    each_rebuilt(|app, archive, how| {
        let dest = tempfile::tempdir().unwrap();
        let op = crate::app::file_ops::FileOp::Copy {
            paths: vec![archive.join("c.txt")],
            dest: dest.path().to_path_buf(),
        };
        settle(app, vec![Effect::FileOp(op)]);
        let got = std::fs::read_to_string(dest.path().join("c.txt")).ok();
        its_own_or_refused(app, got, how);
    });
}

#[test]
fn a_member_yanked_from_a_rebuilt_archive_is_its_own_or_refused() {
    use crate::app::inventory_ops::{InventoryOp, YankSource};
    each_rebuilt(|app, archive, how| {
        let sources = vec![YankSource::plain(archive.join("c.txt"))];
        settle(app, vec![Effect::Inventory(InventoryOp::Yank { sources })]);
        let inventory = &app.state.inventory;
        let got = inventory.items().next().map(|item| {
            let bytes = inventory.read_content(&item.id).unwrap();
            String::from_utf8(bytes).unwrap()
        });
        its_own_or_refused(app, got, how);
    });
}

/// The archive swapped for another and back, as by two `git checkout`s: what
/// is edited in between is written under its own name.
#[test]
fn a_member_edited_while_another_archive_was_there_is_written_as_its_own() {
    for name in NAMES {
        entered(name, false, |app, archive, source| {
            replace(source, &packed(name, REBUILT), true);
            let mut copy = opened(app, archive, "c.txt");
            replace(source, &packed(name, OPENED), true);
            if !copy.exists() {
                copy = opened(app, archive, "c.txt");
            }
            let had = std::fs::read_to_string(&copy).unwrap();
            std::fs::write(&copy, had + "and an edit\n").unwrap();
            // What was said of the archive while it was another has been seen.
            app.state.note_flash_drawn();
            let fx = app.cmd_archive("write");
            settle(app, fx);
            let said = app.flash_text().unwrap_or_default().to_string();
            assert!(said.contains("wrote"), "{name}: {said:?}");
            let written = std::fs::read_to_string(opened(app, archive, "c.txt")).unwrap();
            assert_eq!(written, "original c\nand an edit\n", "{name}");
        });
    }
}

/// An archive only touched, copied over itself or given other permissions is
/// the one spyc listed.
#[test]
fn a_member_of_an_archive_with_the_same_bytes_is_read() {
    use std::os::unix::fs::PermissionsExt;
    for name in NAMES {
        entered(name, false, |app, archive, source| {
            replace(source, &packed(name, OPENED), false);
            std::fs::set_permissions(source, std::fs::Permissions::from_mode(0o600)).unwrap();
            let copy = opened(app, archive, "c.txt");
            let said = app.flash_text().unwrap_or_default();
            let got = std::fs::read_to_string(copy).ok();
            assert_eq!(got.as_deref(), Some("original c\n"), "{name}: {said:?}");
        });
    }
}
