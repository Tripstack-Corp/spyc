//! The trash, in folders of the tests' own: none of them reaches a user's.

mod any_tree;
#[cfg(target_os = "macos")]
mod on_a_disk;

use super::freedesktop::Trash;
use super::{freedesktop, rules};
use crate::fs::atomic::fail_a_sync_after;
use crate::fs::ops;
use std::ffi::{OsStr, OsString};
use std::fs::{self, Permissions};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A folder with no link in its path.
struct Place {
    root: PathBuf,
    _made: TempDir,
}

impl Place {
    fn new() -> Self {
        let made = tempfile::tempdir().unwrap();
        let root = made.path().canonicalize().unwrap();
        Self { root, _made: made }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let at = self.at(name);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, text).unwrap();
        at
    }

    /// Move `at` to this place's home trash.
    fn trash(&self, at: &Path) -> std::io::Result<()> {
        freedesktop::put(&[at.to_path_buf()], &self.at("Trash"))
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn names_in(&self, folder: &str) -> Vec<String> {
        let listed = fs::read_dir(self.at(folder)).unwrap();
        let mut names: Vec<_> = listed
            .map(|one| one.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

fn mode(at: &Path) -> u32 {
    fs::symlink_metadata(at).unwrap().mode() & 0o7777
}

fn close_to(at: &Path, mode: u32) {
    fs::set_permissions(at, Permissions::from_mode(mode)).unwrap();
}

// ── the rules ────────────────────────────────────────────────

#[test]
fn a_path_is_written_byte_by_byte_and_keeps_its_slashes() {
    let path = Path::new(OsStr::from_bytes(b"/a b/100%\n[x]=\xff\xc3\xa9~-_.txt"));
    assert_eq!(
        rules::info(path, "2026-12-28T01:02:03"),
        "[Trash Info]\nPath=/a%20b/100%25%0A%5Bx%5D%3D%FF%C3%A9~-_.txt\n\
         DeletionDate=2026-12-28T01:02:03\n"
    );
}

#[test]
fn a_name_in_the_trash_leaves_room_for_its_info_file() {
    let named = |name: &OsStr, nth| rules::name_in_trash(name, nth);
    assert_eq!(named(OsStr::new("a.txt"), 1), "a.txt");
    assert_eq!(named(OsStr::new("a.txt"), 2), "a.txt.2");
    let not_text = OsString::from(OsStr::from_bytes(&[0xff; 255]));
    for long in ["n".repeat(255).into(), "é".repeat(127).into(), not_text] {
        for nth in [1, 2, 1000] {
            let short = named(&long, nth);
            let info = rules::info_name(&short);
            assert!((250..=255).contains(&info.len()), "{nth}: {}", info.len());
            assert_eq!(short.to_str().is_some(), long.to_str().is_some(), "{nth}");
        }
    }
}

#[test]
fn the_home_trash_is_in_the_data_folder_if_one_is_set() {
    let trash = |data: Option<&str>, home: Option<&str>| {
        rules::home_trash(data.map(Into::into), home.map(Into::into))
    };
    let homes = Some(PathBuf::from("/h/.local/share/Trash"));
    assert_eq!(trash(Some("/d"), Some("/h")), Some("/d/Trash".into()));
    assert_eq!(trash(None, Some("/h")), homes);
    assert_eq!(trash(Some(""), Some("/h")), homes);
    assert_eq!(trash(None, Some("")), None);
}

// ── the freedesktop trash ────────────────────────────────────

#[test]
fn a_file_arrives_as_it_was_and_a_desktop_can_list_it() {
    let place = Place::new();
    let file = place.file("work/a b.txt", "alpha");
    close_to(&file, 0o640);
    let was = fs::metadata(&file).unwrap();
    place.trash(&file).unwrap();
    assert!(!file.exists());
    assert_eq!(place.read("Trash/files/a b.txt"), "alpha");
    let is = fs::metadata(place.at("Trash/files/a b.txt")).unwrap();
    assert_eq!((is.mode(), is.mtime()), (was.mode(), was.mtime()));
    let info = place.read("Trash/info/a b.txt.trashinfo");
    let lines: Vec<_> = info.lines().collect();
    let path = file.to_str().unwrap().replace(' ', "%20");
    assert_eq!(lines[..2], ["[Trash Info]", &format!("Path={path}")]);
    let when = lines[2].strip_prefix("DeletionDate=").unwrap();
    assert!(when.parse::<jiff::civil::DateTime>().is_ok(), "{when}");
    assert_eq!(mode(&place.at("Trash")), 0o700, "it is the user's alone");
}

/// Who asks deletes its own copy after an `Ok`.
#[test]
fn nothing_to_move_is_an_error() {
    let why = super::to_trash(&[]).unwrap_err().to_string();
    assert!(why.contains("nothing"), "{why}");
}

/// Each keeps its own, though a file or an info file is there without the other.
#[test]
fn nothing_in_the_trash_is_replaced() {
    let place = Place::new();
    place.file("Trash/files/a", "no info");
    place.file("Trash/info/a.2.trashinfo", "no file");
    for text in ["one", "two"] {
        let file = place.file("a", text);
        place.trash(&file).unwrap();
    }
    assert_eq!(place.read("Trash/files/a"), "no info");
    assert_eq!(place.read("Trash/files/a.3"), "one");
    assert_eq!(place.read("Trash/files/a.4"), "two");
    assert_eq!(place.read("Trash/info/a.2.trashinfo"), "no file");
    let infos = ["a.2.trashinfo", "a.3.trashinfo", "a.4.trashinfo"];
    assert_eq!(place.names_in("Trash/info"), infos);
}

#[test]
fn of_many_with_one_name_at_once_none_is_lost() {
    let place = Place::new();
    std::thread::scope(|threads| {
        for n in 0..16 {
            let file = place.file(&format!("{n}/same"), &n.to_string());
            let place = &place;
            threads.spawn(move || place.trash(&file).unwrap());
        }
    });
    let names = place.names_in("Trash/files");
    let mut held: Vec<u32> = (names.iter())
        .map(|name| place.read(&format!("Trash/files/{name}")).parse().unwrap())
        .collect();
    held.sort_unstable();
    assert_eq!(held, (0..16).collect::<Vec<_>>());
    assert_eq!(place.names_in("Trash/info").len(), 16);
}

#[test]
fn a_link_is_moved_and_not_what_it_leads_to() {
    let place = Place::new();
    place.file("folder/a", "alpha");
    for (name, to) in [("to-folder", "folder"), ("dangling", "nowhere")] {
        symlink(to, place.at(name)).unwrap();
        place.trash(&place.at(name)).unwrap();
        let there = fs::read_link(place.at("Trash/files").join(name)).unwrap();
        assert_eq!(there, Path::new(to));
    }
    assert_eq!(place.read("folder/a"), "alpha");
}

/// Its `..` changes with the move, which its owner may not write.
#[test]
fn a_folder_closed_to_writing_goes_and_stays_closed() {
    let place = Place::new();
    place.file("closed/a", "alpha");
    close_to(&place.at("closed"), 0o555);
    place.trash(&place.at("closed")).unwrap();
    assert_eq!(place.read("Trash/files/closed/a"), "alpha");
    assert_eq!(mode(&place.at("Trash/files/closed")), 0o555);
    close_to(&place.at("Trash/files/closed"), 0o755);
}

#[test]
fn what_cannot_go_stays_and_leaves_no_info_file() {
    let place = Place::new();
    let file = place.file("shut/a", "alpha");
    close_to(&place.at("shut"), 0o555);
    let refused = place.trash(&file);
    close_to(&place.at("shut"), 0o755);
    assert!(refused.is_err());
    assert_eq!(place.read("shut/a"), "alpha");
    assert_eq!(place.names_in("Trash/files"), Vec::<String>::new());
    assert_eq!(place.names_in("Trash/info"), Vec::<String>::new());
}

/// macOS's disk takes no such name.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_no_text_is_kept() {
    let place = Place::new();
    let name = OsStr::from_bytes(b"a\xffb");
    fs::write(place.root.join(name), "alpha").unwrap();
    place.trash(&place.root.join(name)).unwrap();
    let there = fs::read(place.at("Trash/files").join(name));
    assert_eq!(there.unwrap(), b"alpha");
    let info = place.at("Trash/info").join(rules::info_name(name));
    assert!(fs::read_to_string(info).unwrap().contains("/a%FFb\n"));
}

#[test]
fn a_shared_trash_is_used_if_others_cannot_empty_it() {
    let place = Place::new();
    fs::create_dir(place.at(".Trash")).unwrap();
    close_to(&place.at(".Trash"), 0o1777);
    let file = place.file("sub/a", "alpha");
    let trash = Trash::of_disk(&place.root, uid()).unwrap();
    trash.take(&file, Path::new("sub/a")).unwrap();
    let own = format!(".Trash/{}", uid());
    assert_eq!(place.read(&format!("{own}/files/a")), "alpha");
    let info = place.read(&format!("{own}/info/a.trashinfo"));
    assert!(info.contains("\nPath=sub/a\n"), "{info}");
    assert_eq!(mode(&place.at(&own)), 0o700);
}

#[test]
fn a_shared_trash_that_is_a_link_or_not_sticky_is_passed_over() {
    let not_sticky = Place::new();
    fs::create_dir(not_sticky.at(".Trash")).unwrap();
    close_to(&not_sticky.at(".Trash"), 0o777);
    let link = Place::new();
    fs::create_dir(link.at("theirs")).unwrap();
    close_to(&link.at("theirs"), 0o1777);
    symlink("theirs", link.at(".Trash")).unwrap();
    for place in [not_sticky, link] {
        let file = place.file("a", "alpha");
        let trash = Trash::of_disk(&place.root, uid()).unwrap();
        trash.take(&file, Path::new("a")).unwrap();
        let own = format!(".Trash-{}/files/a", uid());
        assert_eq!(place.read(&own), "alpha");
        assert_eq!(place.names_in(".Trash"), Vec::<String>::new());
    }
}

#[test]
fn a_trash_that_is_a_link_or_anothers_is_refused() {
    let place = Place::new();
    fs::create_dir(place.at("theirs")).unwrap();
    symlink("theirs", place.at(&format!(".Trash-{}", uid()))).unwrap();
    assert!(Trash::of_disk(&place.root, uid()).is_err());
    assert_eq!(place.names_in("theirs"), Vec::<String>::new());
    // As if the folder there were made by the user before this one.
    let other = uid() + 1;
    fs::create_dir(place.at(&format!(".Trash-{other}"))).unwrap();
    assert!(Trash::of_disk(&place.root, other).is_err());
}

// ── a copy to another disk ───────────────────────────────────

#[test]
fn a_copy_over_is_whole_before_its_source_goes() {
    let place = Place::new();
    place.file("from/sub/a", "alpha");
    symlink("sub/a", place.at("from/link")).unwrap();
    close_to(&place.at("from/sub/a"), 0o600);
    let was = fs::metadata(place.at("from/sub/a")).unwrap();
    ops::copy_over(&place.at("from"), &place.at("to")).unwrap();
    assert!(!place.at("from").exists());
    assert_eq!(place.read("to/link"), "alpha");
    let is = fs::metadata(place.at("to/sub/a")).unwrap();
    assert_eq!((is.mode(), is.mtime()), (was.mode(), was.mtime()));
}

/// Nothing can be taken out of the closed folder, so both are there and it is an error.
#[test]
fn a_copy_over_stays_when_its_source_cannot_go() {
    let place = Place::new();
    place.file("from/closed/a", "alpha");
    close_to(&place.at("from/closed"), 0o500);
    assert!(ops::copy_over(&place.at("from"), &place.at("to")).is_err());
    assert_eq!(place.read("from/closed/a"), "alpha");
    assert_eq!(place.read("to/closed/a"), "alpha");
    let closed = mode(&place.at("to/closed"));
    for folder in ["from/closed", "to/closed"] {
        close_to(&place.at(folder), 0o700);
    }
    assert_eq!(closed, 0o500, "the copy is open to its owner");
}

#[test]
fn a_copy_over_that_fails_leaves_all_where_it_was() {
    let place = Place::new();
    place.file("from/a", "alpha");
    place.file("from/shut", "beta");
    close_to(&place.at("from/shut"), 0o000);
    assert!(ops::copy_over(&place.at("from"), &place.at("to")).is_err());
    close_to(&place.at("from/shut"), 0o600);
    assert_eq!(place.read("from/a"), "alpha");
    assert_eq!(place.read("from/shut"), "beta");
    assert!(!place.at("to").exists());
}

/// The trash may be on another disk than what goes there, and the graveyard's copy goes
/// once this is an `Ok` (#2749). The copy stays too: it may be all there.
#[test]
fn a_copy_over_that_cannot_be_flushed_keeps_its_source() {
    let mut failures = 0;
    for n in 0.. {
        let place = Place::new();
        place.file("from/sub/a", "alpha");
        fail_a_sync_after(Some(n));
        let moved = ops::copy_over(&place.at("from"), &place.at("to"));
        if fail_a_sync_after(None).is_some() {
            moved.unwrap();
            break;
        }
        failures += 1;
        assert!(moved.is_err(), "{n}");
        assert_eq!(place.read("from/sub/a"), "alpha");
        assert_eq!(place.read("to/sub/a"), "alpha");
    }
    assert!(failures > 0, "nothing was flushed");
}

// ── macOS ────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
mod macos {
    use super::super::macos::{ITEMS, file_manager, finder, in_order, no_success, script, url};
    use super::*;
    use crate::fork_lock::Fork as _;
    use std::cell::RefCell;
    use std::io;
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// What a stand-in for one of the two ways does.
    #[derive(Clone, Copy)]
    enum Way {
        Moves,
        Refuses,
        /// It says that it did, and didn't.
        Lies,
        /// It moves the first and fails.
        Half,
        /// It gives no answer, and may move them still.
        Silent,
    }

    /// Which ways were asked, for two files, and what came of it.
    fn asked(refuses: &AtomicBool, finder: Way, manager: Way) -> (Vec<&'static str>, String) {
        let place = Place::new();
        let paths = [place.file("a", ""), place.file("b", "")];
        let asked = RefCell::new(Vec::new());
        let way = |name: &'static str, way: Way| {
            let asked = &asked;
            move |paths: &[PathBuf]| {
                asked.borrow_mut().push(name);
                let moved = match way {
                    Way::Moves => paths,
                    Way::Half => &paths[..1],
                    Way::Refuses | Way::Lies | Way::Silent => &[],
                };
                moved.iter().try_for_each(fs::remove_file)?;
                match way {
                    Way::Moves | Way::Lies => Ok(()),
                    Way::Refuses | Way::Half => Err(io::Error::other(name)),
                    Way::Silent => Err(io::Error::new(io::ErrorKind::TimedOut, name)),
                }
            }
        };
        let done = in_order(
            &paths,
            refuses,
            way("finder", finder),
            way("manager", manager),
        );
        let said = done.map_or_else(|e| e.to_string(), |()| "moved".into());
        (asked.take(), said)
    }

    #[test]
    fn finder_is_asked_first_and_its_error_is_the_one_shown() {
        let new = || AtomicBool::new(false);
        let both = vec!["finder", "manager"];
        let moved = || "moved".to_string();
        let finders = || "finder".to_string();
        assert_eq!(
            asked(&new(), Way::Moves, Way::Moves),
            (vec!["finder"], moved())
        );
        assert_eq!(
            asked(&new(), Way::Refuses, Way::Moves),
            (both.clone(), moved())
        );
        assert_eq!(
            asked(&new(), Way::Refuses, Way::Refuses),
            (both.clone(), finders())
        );
        assert_eq!(
            asked(&new(), Way::Refuses, Way::Lies),
            (both.clone(), finders())
        );
        assert_eq!(asked(&new(), Way::Lies, Way::Moves), (both, moved()));
        // Nothing says that the one that went is in the trash.
        assert_eq!(
            asked(&new(), Way::Half, Way::Moves),
            (vec!["finder"], finders())
        );
    }

    /// By what `osascript` itself writes of each error, and when a signal ends it.
    #[test]
    fn only_a_script_with_no_answer_leaves_it_open_what_finder_does() {
        let of = |number: i32| {
            let fails = format!("error \"no (-1712) luck\" number {number}");
            let mut script = Command::new("/usr/bin/osascript");
            let said = script.args(["-e", &fails]).fork_output().unwrap();
            assert!(!said.status.success());
            let why = String::from_utf8(said.stderr).unwrap();
            no_success(said.status.code(), &why)
        };
        assert_eq!(of(-1712).kind(), io::ErrorKind::TimedOut);
        for number in [-1743, -10810, -17120] {
            let e = of(number);
            assert_eq!(e.kind(), io::ErrorKind::Other, "{e}");
            assert!(e.to_string().contains(&number.to_string()), "{e}");
        }
        assert_eq!(no_success(None, "").kind(), io::ErrorKind::TimedOut);
    }

    /// Nothing says that Finder has let go of what it was handed.
    #[test]
    fn what_finder_may_still_be_moving_is_tried_no_other_way() {
        let refuses = AtomicBool::new(false);
        let done = asked(&refuses, Way::Silent, Way::Moves);
        assert_eq!(done, (vec!["finder"], "finder".to_string()));
        assert!(!refuses.load(Ordering::Relaxed), "it refused nothing");
    }

    #[test]
    fn finder_is_asked_no_more_once_the_other_way_worked() {
        let refuses = AtomicBool::new(false);
        asked(&refuses, Way::Refuses, Way::Refuses);
        assert!(!refuses.load(Ordering::Relaxed), "neither worked");
        asked(&refuses, Way::Refuses, Way::Moves);
        let (ways, said) = asked(&refuses, Way::Moves, Way::Moves);
        assert_eq!((ways, said.as_str()), (vec!["manager"], "moved"));
    }

    /// Names that would end a text in AppleScript, or be another path once read as one.
    const ODD: [&str; 7] = [
        "a\"b",
        "back\\slash",
        "\" & (do shell script \"false\") & \"",
        "two\nlines",
        "co:lon",
        "e\u{301} and \u{e9} \u{1f980}",
        "-e",
    ];

    #[test]
    fn a_path_is_an_argument_of_the_script_and_never_in_its_text() {
        let paths = ODD.map(|name| Path::new("/x").join(name));
        let script = script(&paths).unwrap();
        let args: Vec<_> = script.get_args().collect();
        assert_eq!(args[0], "-e");
        assert!(!args[1].to_str().unwrap().contains("/x"));
        assert_eq!(args[2..], paths.each_ref().map(|at| at.as_os_str()));
    }

    /// The part of the script that reads its arguments, run without Finder's. AppleScript
    /// takes an accent apart from its letter, which is one name to macOS's disks.
    #[test]
    fn the_script_reads_each_path_as_it_is() {
        use unicode_normalization::UnicodeNormalization as _;
        for name in ODD {
            let at = Path::new("/x").join(name);
            let read = format!("{ITEMS}return POSIX path of item 1 of theItems\nend run");
            let said = Command::new("/usr/bin/osascript")
                .args(["-e", &read])
                .arg(&at)
                .fork_output()
                .unwrap();
            let text = String::from_utf8(said.stdout).unwrap();
            let text = text.strip_suffix('\n').unwrap();
            assert!(text.nfd().eq(at.to_str().unwrap().nfd()), "{text:?}");
        }
    }

    #[test]
    fn a_url_leads_back_to_its_file_and_a_link_is_no_folder() {
        let place = Place::new();
        for name in ODD {
            url(&place.file(name, "")).unwrap_or_else(|e| panic!("{name:?}: {e}"));
        }
        fs::create_dir(place.at("folder")).unwrap();
        symlink("folder", place.at("link")).unwrap();
        let text = |name: &str| url(&place.at(name)).unwrap().absoluteString().unwrap();
        assert!(text("folder").to_string().ends_with("/folder/"));
        assert!(text("link").to_string().ends_with("/link"));
        let not_text = place.root.join(OsStr::from_bytes(b"\xff"));
        assert!(url(&not_text).is_err());
    }

    /// By hand: `SPYC_TRASH_THIS` names a file made for it, which goes to the user's own
    /// trash and stays there. `--nocapture` shows what each way said.
    #[test]
    #[ignore = "moves a file to the user's own trash"]
    fn the_real_trash_takes_a_file() {
        let at = std::env::var_os("SPYC_TRASH_THIS").expect("SPYC_TRASH_THIS names a file");
        let told = |name: &'static str, way: fn(&[PathBuf]) -> io::Result<()>| {
            move |paths: &[PathBuf]| way(paths).inspect_err(|e| println!("{name} refused: {e}"))
        };
        let (finder, manager) = (told("Finder", finder), told("NSFileManager", file_manager));
        in_order(&[at.into()], &AtomicBool::new(false), finder, manager).unwrap();
    }
}
