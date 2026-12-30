//! Both trashes on disks of a test's own: what `NSFileManager` moves there goes to that
//! disk's trash and not to the user's.

use super::super::macos::{file_manager, is_for_finder};
use super::*;
use crate::fork_lock::Fork as _;
use std::process::Command;

/// A disk image, let go when this drops.
struct Disk {
    at: PathBuf,
    place: Place,
}

impl Disk {
    fn new(kind: &str) -> Self {
        let place = Place::new();
        let (image, at) = (place.at("image.sparseimage"), place.at("disk"));
        fs::create_dir(&at).unwrap();
        let make = ["create", "-quiet", "-size", "40m", "-type", "SPARSE", "-fs"];
        hdiutil(&[&make[..], &[kind]].concat(), &image);
        let on = at.to_str().unwrap();
        let attach = ["attach", "-quiet", "-nobrowse", "-mountpoint", on];
        hdiutil(&attach, &image);
        Self { at, place }
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        self.place.file(&format!("disk/{name}"), text)
    }

    /// Where `name` is in the trash that macOS keeps on this disk.
    fn trashed(&self, name: &str) -> PathBuf {
        self.at.join(format!(".Trashes/{}", uid())).join(name)
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        hdiutil(&["detach", "-quiet", "-force"], &self.at);
    }
}

fn hdiutil(args: &[&str], on: &Path) {
    let done = Command::new("hdiutil").args(args).arg(on).fork_status();
    assert!(done.unwrap().success(), "hdiutil {args:?}");
}

#[test]
fn odd_names_and_links_arrive_and_none_replaces_another() {
    let disk = Disk::new("APFS");
    let folder = disk.file("folder/a", "alpha").parent().unwrap().to_owned();
    let odd = [
        "q\"u\\o",
        "two\nlines",
        "e\u{301} \u{1f980} \u{6f22}",
        "-r",
        "co:lon",
    ];
    let mut paths = odd.map(|name| disk.file(name, name)).to_vec();
    for (name, to) in [("to-folder", "folder"), ("dangling", "nowhere")] {
        symlink(to, disk.at.join(name)).unwrap();
        paths.push(disk.at.join(name));
    }
    file_manager(&paths).unwrap();
    assert!(paths.iter().all(|at| fs::symlink_metadata(at).is_err()));
    for name in odd {
        assert_eq!(fs::read_to_string(disk.trashed(name)).unwrap(), name);
    }
    let link = fs::read_link(disk.trashed("to-folder"));
    assert_eq!(link.unwrap(), Path::new("folder"));
    assert_eq!(fs::read_to_string(folder.join("a")).unwrap(), "alpha");

    file_manager(&[disk.file("-r", "another")]).unwrap();
    assert_eq!(fs::read_to_string(disk.trashed("-r")).unwrap(), "-r");
}

/// Set in a copy of the test below: the disk it trashes files on, and which copy it is.
const COPY: &str = "SPYC_TRASH_COPY";
const NTH: &str = "SPYC_TRASH_NTH";

/// macOS looks for a free name and then moves the file there, over what another process
/// put there meanwhile.
#[test]
fn of_files_with_one_name_from_many_spycs_none_is_lost() {
    const COPIES: usize = 4;
    const FILES: usize = 100;
    if let Some(at) = std::env::var_os(COPY).map(PathBuf::from) {
        let nth = std::env::var(NTH).unwrap();
        let files: Vec<_> = (0..FILES)
            .map(|n| at.join(format!("{nth}-{n}/same.txt")))
            .collect();
        for file in &files {
            fs::create_dir(file.parent().unwrap()).unwrap();
            fs::write(file, file.to_str().unwrap()).unwrap();
        }
        fs::write(at.join(format!("ready-{nth}")), "").unwrap();
        let ready = |nth| at.join(format!("ready-{nth}")).exists();
        while !(0..COPIES).all(ready) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        crate::state::with_state_root(&at.join("state"), || {
            for file in files {
                file_manager(&[file]).unwrap();
            }
        });
        return;
    }
    let disk = Disk::new("APFS");
    // Makes the disk's trash, which the copies would race to do.
    file_manager(&[disk.file("first", "")]).unwrap();
    crate::state::private::make_dir(&disk.at.join("state")).unwrap();
    let me = std::thread::current().name().unwrap().to_owned();
    std::thread::scope(|threads| {
        for nth in 0..COPIES {
            let mut copy = Command::new(std::env::current_exe().unwrap());
            copy.args(["--exact", &me]).env(COPY, &disk.at);
            copy.env(NTH, nth.to_string());
            threads.spawn(move || {
                let out = copy.fork_output().unwrap();
                let said = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success(), "{said}");
            });
        }
    });
    let there = fs::read_dir(disk.trashed("")).unwrap();
    let there = there.map(|one| one.unwrap().path());
    let same = there.filter(|at| at.file_name().unwrap().as_bytes().starts_with(b"same"));
    let held: std::collections::BTreeSet<_> = same.map(|at| fs::read(at).unwrap()).collect();
    assert_eq!(held.len(), COPIES * FILES);
}

/// A folder's `..` changes with a move, for which its owner must be let write in it.
/// Without that such an entry never leaves the graveyard.
#[test]
fn a_folder_closed_to_writing_goes_to_the_trash_of_macos() {
    let disk = Disk::new("APFS");
    let closed = disk.file("closed/a", "alpha").parent().unwrap().to_owned();
    close_to(&closed, 0o555);
    let moved = file_manager(std::slice::from_ref(&closed));
    assert!(moved.is_ok(), "{moved:?}");
    assert!(!closed.exists());
    assert_eq!(mode(&disk.trashed("closed")), 0o555);
}

/// Its mode is given back where it is: under another name in the trash, or here.
#[test]
fn a_closed_folder_is_closed_again_wherever_it_ends_up() {
    let disk = Disk::new("APFS");
    let closed = || {
        let closed = disk.file("closed/a", "alpha").parent().unwrap().to_owned();
        close_to(&closed, 0o555);
        closed
    };
    for _ in 0..2 {
        file_manager(&[closed()]).unwrap();
    }
    let trash = disk.trashed("");
    let there = fs::read_dir(&trash).unwrap().map(|one| one.unwrap().path());
    let there: Vec<_> = there.filter(|at| at.is_dir()).collect();
    let modes: Vec<_> = there.iter().map(|at| mode(at)).collect();
    assert_eq!(modes, [0o555, 0o555], "{there:?}");

    let none = without_a_trash();
    let stays = none.file("closed/a", "alpha").parent().unwrap().to_owned();
    close_to(&stays, 0o555);
    assert!(file_manager(std::slice::from_ref(&stays)).is_err());
    assert_eq!(mode(&stays), 0o555);
}

/// A disk that can have no trash: a file is where it would be.
fn without_a_trash() -> Disk {
    let disk = Disk::new("APFS");
    let _ = fs::remove_dir_all(disk.at.join(".Trashes"));
    disk.file(".Trashes", "");
    disk
}

/// Finder may delete at once what is on a disk with no trash, may ask the user about a
/// closed folder, and doesn't find what went along with a file.
#[test]
fn finder_is_asked_only_about_what_goes_to_a_trash_by_itself() {
    let disk = Disk::new("APFS");
    let a = disk.file("a", "alpha");
    let paths = std::slice::from_ref(&a);
    assert!(!is_for_finder(paths), "this disk's trash isn't made yet");
    file_manager(&[disk.file("first", "")]).unwrap();
    assert!(is_for_finder(paths));

    let closed = disk.file("closed/b", "beta").parent().unwrap().to_owned();
    assert!(is_for_finder(&[a.clone(), closed.clone()]));
    close_to(&closed, 0o555);
    assert!(!is_for_finder(&[a.clone(), closed]));

    let beside = disk.file("._a", "");
    assert!(is_for_finder(std::slice::from_ref(&beside)), "it is alone");
    assert!(!is_for_finder(&[beside, a]));

    let none = without_a_trash();
    let a = none.file("a", "alpha");
    assert!(!is_for_finder(std::slice::from_ref(&a)));
    assert!(file_manager(std::slice::from_ref(&a)).is_err());
    assert_eq!(fs::read_to_string(&a).unwrap(), "alpha");
}

/// Where a disk has attributes, a file with such a name is one like any other.
#[test]
fn a_file_named_as_anothers_attributes_goes_by_itself() {
    let disk = Disk::new("APFS");
    let paths = ["._a", "a"].map(|name| disk.file(name, name));
    file_manager(&paths).unwrap();
    for name in ["._a", "a"] {
        assert_eq!(fs::read_to_string(disk.trashed(name)).unwrap(), name);
    }
}

#[test]
fn an_item_that_has_gone_is_an_error_and_the_next_stays() {
    let disk = Disk::new("APFS");
    let paths = ["a", "gone", "b"].map(|name| disk.file(name, name));
    fs::remove_file(&paths[1]).unwrap();
    assert!(file_manager(&paths).is_err());
    assert_eq!(fs::read_to_string(disk.trashed("a")).unwrap(), "a");
    assert_eq!(fs::read_to_string(&paths[2]).unwrap(), "b");
}

/// Listed as a purge lists what it unpacked. On such a disk macOS keeps a file's
/// attributes beside it, in `._NAME`, which goes along with the file.
#[test]
fn what_is_unpacked_on_a_disk_with_no_attributes_goes_whole() {
    let disk = Disk::new("ExFAT");
    let mut tar = tar::Builder::new(Vec::new());
    let packed = disk.place.file("a", "alpha");
    tar.append_path_with_name(packed, "a").unwrap();
    let held = disk.at.join("held");
    fs::create_dir(&held).unwrap();
    ops::unpack_new(&tar.into_inner().unwrap()[..], "a", &held).unwrap();
    let listed = fs::read_dir(&held).unwrap();
    let listed: Vec<_> = listed.map(|one| one.unwrap().path()).collect();
    let moved = file_manager(&listed);
    assert!(moved.is_ok(), "{moved:?} of {listed:?}");
}

/// A restore that was cut short goes on there too, past those that macOS made anew.
#[test]
fn a_restore_goes_on_from_one_cut_short_on_a_disk_with_no_attributes() {
    let disk = Disk::new("ExFAT");
    let packed = disk.place.file("a", "alpha");
    let mut tar = tar::Builder::new(Vec::new());
    for name in ["d/a", "d/sub/b"] {
        tar.append_path_with_name(&packed, name).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    ops::unpack_new(&tar[..], "d", &disk.at).unwrap();
    let last = disk.at.join("d/sub/b");
    fs::remove_file(&last).unwrap();
    let again = ops::unpack_new(&tar[..], "d", &disk.at);
    assert!(again.is_ok(), "{again:?}");
    assert_eq!(fs::read_to_string(last).unwrap(), "alpha");
}

/// The next one after one that was cut short may find the disk full: it leaves what is
/// there as it was, and one after that brings the rest.
#[test]
fn a_restore_that_goes_on_on_a_full_disk_changes_nothing() {
    let disk = Disk::new("APFS");
    let mut tar = tar::Builder::new(Vec::new());
    let big = "b".repeat(8 << 20);
    for (name, text) in [("d/a", "alpha"), ("d/b", &big), ("d/sub/c", "gamma")] {
        let packed = disk.place.file("packed", text);
        tar.append_path_with_name(&packed, name).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    ops::unpack_new(&tar[..], "d", &disk.at).unwrap();
    for name in ["d/b", "d/sub/c"] {
        fs::remove_file(disk.at.join(name)).unwrap();
    }
    disk.file("d/mine", "new");
    let filler = disk.at.join("filler");
    let mut fills = fs::File::create(&filler).unwrap();
    let mebibyte = vec![7; 1 << 20];
    while std::io::Write::write_all(&mut fills, &mebibyte).is_ok() {}
    drop(fills);

    let full = ops::unpack_new(&tar[..], "d", &disk.at);
    assert!(full.is_err(), "premise: it is full");
    assert_eq!(disk.place.names_in("disk/d"), ["a", "mine", "sub"]);
    assert_eq!(disk.place.names_in("disk/d/sub"), [] as [&str; 0]);

    fs::remove_file(filler).unwrap();
    ops::unpack_new(&tar[..], "d", &disk.at).unwrap();
    assert_eq!(disk.place.names_in("disk/d"), ["a", "b", "mine", "sub"]);
    assert_eq!(disk.place.read("disk/d/sub/c"), "gamma");
    assert_eq!(disk.place.read("disk/d/mine"), "new");
}

#[test]
fn a_file_on_another_disk_goes_to_a_trash_there_or_home_as_a_copy() {
    let disk = Disk::new("APFS");
    let own = format!("disk/.Trash-{}", uid());
    disk.place.trash(&disk.file("sub/a", "alpha")).unwrap();
    assert_eq!(disk.place.read(&format!("{own}/files/a")), "alpha");
    let info = disk.place.read(&format!("{own}/info/a.trashinfo"));
    assert!(info.contains("\nPath=sub/a\n"), "{info}");
    assert!(!disk.place.at("Trash").exists());

    fs::remove_dir_all(disk.place.at(&own)).unwrap();
    disk.place.file(&own, "no folder");
    let at = disk.file("sub/b", "beta");
    disk.place.trash(&at).unwrap();
    assert!(!at.exists());
    assert_eq!(disk.place.read("Trash/files/b"), "beta");
    let info = disk.place.read("Trash/info/b.trashinfo");
    assert!(info.contains("/disk/sub/b\n"), "{info}");
}

/// What was copied of it is closed as well, and has to go all the same: with an info file
/// beside it, a part of the folder would be listed as the whole.
#[test]
fn a_copy_cut_short_with_closed_folders_in_it_leaves_nothing_there() {
    let disk = Disk::new("APFS");
    let folder = disk.place.at("folder");
    let closed: Vec<_> = (0..8).map(|n| format!("folder/{n}")).collect();
    for name in &closed {
        disk.place.file(&format!("{name}/a"), "alpha");
        close_to(&disk.place.at(name), 0o500);
    }
    close_to(&disk.place.file("folder/shut", "beta"), 0o000);
    let home = disk.at.join("Trash");
    let moved = freedesktop::put(std::slice::from_ref(&folder), &home);
    let left = ["files", "info"].map(|part| disk.place.names_in(&format!("disk/Trash/{part}")));
    for name in &closed {
        close_to(&disk.place.at(name), 0o700);
    }
    assert!(moved.is_err());
    assert_eq!(disk.place.names_in("folder").len(), 9);
    assert_eq!(left, [Vec::<String>::new(), Vec::new()], "{moved:?}");
}

#[test]
fn a_copy_that_a_full_disk_stops_leaves_nothing_there_and_all_here() {
    let disk = Disk::new("APFS");
    let long = 60 << 20;
    let folder = disk.place.file("folder/z", &"n".repeat(long));
    disk.place.file("folder/a", "alpha");
    let folder = folder.parent().unwrap();
    let home = disk.at.join("Trash");
    assert!(freedesktop::put(&[folder.to_owned()], &home).is_err());
    assert_eq!(disk.place.names_in("folder"), ["a", "z"]);
    let z = fs::metadata(folder.join("z")).unwrap();
    assert_eq!(z.len(), long as u64);
    for part in ["files", "info"] {
        let left = disk.place.names_in(&format!("disk/Trash/{part}"));
        assert_eq!(left, Vec::<String>::new(), "{part}");
    }
}
