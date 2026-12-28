//! What is there under another name than the one brought, where the disk takes the two for
//! one: it is another file, and is never replaced, whichever `c` or `M` left it there.

use super::disk_tests::plain_names;
use super::one_name_tests::{BOTH, Brings, Three, refs};
#[cfg(target_os = "macos")]
use super::tests::names;
use super::*;
use tempfile::tempdir;

/// Each way to bring one: by `c`, by `M` and by an `M` to another disk.
pub(super) fn ways() -> [(&'static str, Brings); 3] {
    fn far(sources: &[&Path], to: &Path) -> io::Result<()> {
        let mut copies = Copies::of(sources, Apart::default(), "move");
        for src in sources {
            move_by_copying(src, &to.join(src.file_name().unwrap()), &mut copies)?;
        }
        copies.whole()
    }
    [BOTH[0], BOTH[1], ("move far", far)]
}

/// Real names on a disk that takes two for one, as most Macs' own does.
#[cfg(target_os = "macos")]
mod on_a_macs_disk {
    use super::*;
    use std::os::unix::fs::symlink;

    /// What is there and what comes: by case, and by how an accent is composed.
    const PAIRS: [(&str, &str); 3] = [
        ("notes", "Notes"),
        ("Notes", "notes"),
        ("caf\u{e9}", "cafe\u{301}"),
    ];

    /// The second of the two, still picked, when the same `M` is made again.
    #[test]
    fn a_file_there_under_another_name_is_never_replaced() {
        for (way, bring) in ways() {
            for (there, comes) in PAIRS {
                for (old, new) in [("1", "2"), ("", "2"), ("1", ""), ("same", "same")] {
                    let how = format!("{way}, {comes:?} to {there:?}, {old:?} and {new:?}");
                    let three = Three::new();
                    three.write(&format!("to/{there}"), old);
                    assert!(
                        three.at("to").join(comes).exists(),
                        "{how}: the disk has them as two: run this on one that doesn't"
                    );
                    let picked = [
                        three.write(&format!("one/{comes}"), new),
                        three.write("one/z", "3"),
                    ];
                    let why = bring(&refs(&picked), &three.at("to")).expect_err(&how);
                    let why = why.to_string();
                    assert!(why.contains(comes) && why.contains(there), "{how}: {why}");
                    assert_eq!(names(&three.at("to")), [there, "z"], "{how}");
                    assert_eq!(three.held(&format!("to/{there}")), old, "{how}");
                    assert_eq!(three.held(&format!("one/{comes}")), new, "{how}");
                    assert_eq!(three.held("to/z"), "3", "{how}");
                }
            }
        }
    }

    /// It is another folder: nothing is mixed into it, nor is a file in it replaced by
    /// one of the same name.
    #[test]
    fn a_folder_there_under_another_name_takes_nothing() {
        for (how, bring) in ways() {
            let three = Three::new();
            three.write("to/dir/x", "1");
            three.write("one/Dir/x", "2");
            three.write("one/Dir/only", "2");
            let picked = [three.at("one/Dir"), three.write("one/z", "3")];
            let why = bring(&refs(&picked), &three.at("to")).expect_err(how);
            assert!(why.to_string().contains("one/Dir"), "{how}: {why}");
            assert_eq!(names(&three.at("to")), ["dir", "z"], "{how}");
            assert_eq!(names(&three.at("to/dir")), ["x"], "{how}");
            assert_eq!(three.held("to/dir/x"), "1", "{how}");
            assert_eq!(names(&three.at("one/Dir")), ["only", "x"], "{how}");
        }
    }

    /// In a folder that is in both, where a move then keeps all of its source.
    #[test]
    fn one_deep_in_a_folder_is_never_replaced() {
        for (how, bring) in [ways()[0], ways()[2]] {
            let three = Three::new();
            three.write("to/d/deep/notes", "1");
            three.write("one/d/deep/Notes", "2");
            three.write("one/d/deep/z", "3");
            let why = bring(&[&three.at("one/d")], &three.at("to")).expect_err(how);
            assert!(why.to_string().contains("deep/Notes"), "{how}: {why}");
            assert_eq!(names(&three.at("to/d/deep")), ["notes", "z"], "{how}");
            assert_eq!(three.held("to/d/deep/notes"), "1", "{how}");
            assert_eq!(names(&three.at("one/d/deep")), ["Notes", "z"], "{how}");
        }
    }

    /// Nor is what a link there leads to, and a link with the same text isn't the one
    /// that comes.
    #[test]
    fn a_link_there_under_another_name_is_another_too() {
        for (how, bring) in ways() {
            let three = Three::new();
            let kept = three.write("two/kept", "1");
            symlink(&kept, three.at("to/notes")).unwrap();
            let comes = three.write("one/Notes", "2");
            bring(&[&comes], &three.at("to")).expect_err(how);
            assert_eq!(three.held("two/kept"), "1", "{how}");
            assert_eq!(names(&three.at("to")), ["notes"], "{how}");

            fs::remove_file(&comes).unwrap();
            symlink(&kept, &comes).unwrap();
            bring(&[&comes], &three.at("to")).expect_err(how);
            assert!(fs::read_link(&comes).is_ok(), "{how}: it stays");
        }
    }
}

/// One of exactly the same name is replaced as ever, on any disk.
#[test]
fn a_file_there_under_the_same_name_is_replaced() {
    for (how, bring) in ways() {
        for name in ["notes", "caf\u{e9}", "cafe\u{301}", "\u{df}"] {
            let three = Three::new();
            three.write(&format!("to/{name}"), "1");
            three.write(&format!("to/d/{name}"), "1");
            three.write(&format!("one/d/{name}"), "2");
            let picked = [three.write(&format!("one/{name}"), "2"), three.at("one/d")];
            // A rename puts no folder in the place of one with something in it.
            let picked = &picked[..if how == "move" { 1 } else { 2 }];
            let done = bring(&refs(picked), &three.at("to"));
            done.unwrap_or_else(|e| panic!("{how}, {name}: {e}"));
            assert_eq!(three.held(&format!("to/{name}")), "2", "{how}");
            let deep = if picked.len() == 1 { "1" } else { "2" };
            assert_eq!(three.held(&format!("to/d/{name}")), deep, "{how}");
        }
    }
}

/// A disk that gives a name back in another form than it was given, as HFS+ does an
/// accent: the same file brought twice still has the same name, and replaces the first.
/// `Case` and `case` are two there too.
#[test]
#[ignore = "needs a folder on a disk that folds accents, named by SPYC_TEST_FOLDING_DISK"]
fn on_a_disk_that_folds_accents_a_file_brought_twice_has_the_same_name() {
    let disk = std::env::var_os("SPYC_TEST_FOLDING_DISK").expect("a folder to work in");
    for (how, bring) in ways() {
        let (from, to) = (tempdir().unwrap(), tempfile::tempdir_in(&disk).unwrap());
        let (given, back) = ("caf\u{e9}", "cafe\u{301}");
        for held in ["1", "2"] {
            fs::write(from.path().join(given), held).unwrap();
            let done = bring(&[&from.path().join(given)], to.path());
            done.unwrap_or_else(|e| panic!("{how}, {held}: {e}"));
            assert_eq!(plain_names(to.path()), [back], "{how}");
            let there = fs::read_to_string(to.path().join(given)).unwrap();
            assert_eq!(there, held, "{how}");
        }
        for other in ["CAF\u{e9}", "Cafe\u{301}"] {
            let other = from.path().join(other);
            fs::write(&other, "3").unwrap();
            bring(&[&other], to.path()).expect_err(how);
            assert_eq!(plain_names(to.path()), [back], "{how}");
            let there = fs::read_to_string(to.path().join(given)).unwrap();
            assert_eq!(there, "2", "{how}");
            fs::remove_file(&other).unwrap();
        }
    }
}

/// Another program may put a file of another name in the place of one that was there
/// when the folder was listed.
#[cfg(target_os = "macos")]
#[test]
fn a_file_whose_name_changed_since_the_folder_was_listed_is_never_replaced() {
    let three = Three::new();
    for name in ["a", "notes"] {
        three.write(&format!("to/{name}"), "1");
        three.write(&format!("one/{name}"), "2");
    }
    let to = three.at("to");
    let from = [three.at("one/a"), three.at("one/notes")];
    let mut copies = Copies::of(&refs(&from), Apart::default(), "copy");
    copy_selection_by(&[&from[0]], &to, &mut copies).unwrap();
    fs::remove_file(to.join("notes")).unwrap();
    three.write("to/Notes", "theirs");
    copy_selection_by(&[&from[1]], &to, &mut copies).unwrap();
    copies.whole().expect_err("one is skipped");
    assert_eq!(three.held("to/Notes"), "theirs");
}

/// A move removes its source, so what that one alone has beside its bytes counts.
#[cfg(target_os = "macos")]
#[test]
fn a_move_never_drops_the_attributes_of_a_read_only_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let three = Three::new();
    let picked = [three.write("one/f", "1")];
    let name = "com.example.tag";
    rustix::fs::setxattr(&picked[0], name, b"red", rustix::fs::XattrFlags::empty()).unwrap();
    for at in [&picked[0], &three.write("to/f", "1")] {
        fs::set_permissions(at, fs::Permissions::from_mode(0o444)).unwrap();
    }
    let why = ways()[2].1(&refs(&picked), &three.at("to")).expect_err("it has a tag");
    assert!(why.to_string().contains("can't be replaced"), "{why}");
    assert_eq!(three.held("one/f"), "1");
}

/// A move that failed part-way, made again: a read-only file it brought is there already.
#[test]
fn a_read_only_file_that_an_earlier_one_brought_doesnt_stop_the_next() {
    use std::os::unix::fs::PermissionsExt as _;
    for (how, bring) in [ways()[0], ways()[2]] {
        let three = Three::new();
        let read_only = |name: &str, held: &str| {
            let at = three.write(name, held);
            fs::set_permissions(&at, fs::Permissions::from_mode(0o444)).unwrap();
        };
        read_only("one/d/object", "1");
        three.write("one/d/z", "3");
        read_only("to/d/object", "1");
        let done = bring(&[&three.at("one/d")], &three.at("to"));
        done.unwrap_or_else(|e| panic!("{how}: {e}"));
        assert_eq!(three.held("to/d/object"), "1", "{how}");
        assert_eq!(three.held("to/d/z"), "3", "{how}");
        assert_eq!(three.at("one/d").exists(), how == "copy", "{how}");

        // One with another text is refused as ever.
        read_only("two/d/object", "2");
        let why = bring(&[&three.at("two/d")], &three.at("to")).expect_err(how);
        assert!(
            why.to_string().contains("can't be replaced"),
            "{how}: {why}"
        );
        assert_eq!(three.held("to/d/object"), "1", "{how}");
        assert_eq!(three.held("two/d/object"), "2", "{how}");
    }
}
