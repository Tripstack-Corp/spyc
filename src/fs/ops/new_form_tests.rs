//! A move that only gives a file another form of its own name, by case or by how an accent
//! is composed, on a disk that takes the two for one.

use super::one_name_tests::{Three, refs};
use super::tests::names;
use super::*;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

const PAIRS: [(&str, &str); 4] = [
    ("notes", "Notes"),
    ("Notes", "nOTES"),
    ("caf\u{e9}", "cafe\u{301}"),
    ("cafe\u{301}", "CAF\u{c9}"),
];

const KINDS: [&str; 6] = [
    "a file",
    "an empty one",
    "one to read",
    "a folder",
    "a link",
    "a dead link",
];

fn number(at: &Path) -> u64 {
    fs::symlink_metadata(at).unwrap().ino()
}

/// The folder is typed as the user is in it, or by another way there.
#[test]
fn a_file_or_a_folder_takes_the_new_form_of_its_name() {
    for (was, new) in PAIRS {
        for (what, folder) in KINDS
            .iter()
            .flat_map(|what| [(what, "to"), (what, "one/../to")])
        {
            let how = format!("{what}, {was:?} to {folder}/{new:?}");
            let three = Three::new();
            let at = three.at("to").join(was);
            three.write("two/held", "1");
            match *what {
                "a folder" => _ = three.write(&format!("to/{was}/in"), "1"),
                "a link" => symlink("../two", &at).unwrap(),
                "a dead link" => symlink("nowhere", &at).unwrap(),
                "an empty one" => fs::write(&at, "").unwrap(),
                _ => fs::write(&at, "1").unwrap(),
            }
            if *what == "one to read" {
                fs::set_permissions(&at, fs::Permissions::from_mode(0o400)).unwrap();
            }
            let before = number(&at);
            move_selection_to(&[&at], &three.at(folder).join(new))
                .unwrap_or_else(|e| panic!("{how}: {e}"));
            assert_eq!(names(&three.at("to")), [new], "{how}");
            assert_eq!(names(&three.at("two")), ["held"], "{how}");
            let now = three.at("to").join(new);
            assert_eq!(number(&now), before, "{how}");
            match *what {
                "a folder" => assert_eq!(names(&now), ["in"], "{how}"),
                "a link" | "a dead link" => assert!(now.is_symlink(), "{how}"),
                "an empty one" => assert_eq!(fs::read(&now).unwrap(), b"", "{how}"),
                _ => assert_eq!(fs::read(&now).unwrap(), b"1", "{how}"),
            }
        }
    }
}

/// Two hard links are two names, and only the one that is moved gets another.
#[test]
fn another_name_of_the_same_file_is_never_taken() {
    let three = Three::new();
    let a = three.write("to/a", "1");
    fs::hard_link(&a, three.at("to/b")).unwrap();
    for dest in ["to/b", "to/B"] {
        let why = move_selection_to(&[&a], &three.at(dest)).expect_err(dest);
        assert!(why.to_string().contains("are the same file"), "{why}");
        assert_eq!(names(&three.at("to")), ["a", "b"], "{dest}");
    }
    move_selection_to(&[&a], &three.at("to/A")).unwrap();
    assert_eq!(names(&three.at("to")), ["A", "b"]);
    assert_eq!(three.held("to/b"), "1");
}

/// A link to a file is another file than that one, and so is what has the name in
/// another folder.
#[test]
fn only_the_file_itself_is_renamed() {
    let three = Three::new();
    let notes = three.write("to/notes", "1");
    let link = three.at("to/link");
    symlink("notes", &link).unwrap();
    let other = three.at("one/notes");
    fs::hard_link(&notes, &other).unwrap();
    for (src, dest) in [
        (&notes, "to/LINK"),
        (&link, "to/NOTES"),
        (&other, "to/NOTES"),
    ] {
        move_selection_to(&[src], &three.at(dest)).expect_err(dest);
        assert_eq!(names(&three.at("to")), ["link", "notes"], "{dest}");
        assert_eq!(names(&three.at("one")), ["notes"], "{dest}");
        assert_eq!(three.held("to/notes"), "1", "{dest}");
    }
}

/// A copy would need two places, and several can't have one name.
#[test]
fn a_copy_and_a_move_of_several_are_refused_as_ever() {
    let three = Three::new();
    let both = [three.write("to/notes/in", "1"), three.write("to/z", "2")];
    let notes = both[0].parent().unwrap();
    copy_selection_to(&[notes], &three.at("to/Notes")).expect_err("a copy");
    move_selection_to(&[notes, &both[1]], &three.at("to/Notes")).expect_err("several");
    copy_selection_to(&refs(&both[1..]), &three.at("to/Z")).expect_err("a copy of a file");
    assert_eq!(names(&three.at("to")), ["notes", "z"]);
    assert_eq!(three.held("to/notes/in"), "1");
}
