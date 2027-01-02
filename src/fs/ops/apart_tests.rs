//! What a copy leaves of the folder its files are made in, and which of them it
//! may remove; and files that a flag or an ACL keeps from being moved.

use super::apart::meanwhile;
use super::tests::{NEW, OLD, names, over_another};
use super::*;
use crate::fs::atomic::{Step, steps_of};
use rustix::fs::{FlockOperation, flock};
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::rc::Rc;
use tempfile::tempdir;

/// The folder a copy makes its files in, in `dest`, while one runs there.
fn apart_in(dest: &Path) -> Option<PathBuf> {
    let made = |name: &String| name.starts_with(".spyc-copy-");
    names(dest).into_iter().find(made).map(|n| dest.join(n))
}

fn copy_folder(from: &Path, to: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::create_dir(to).unwrap();
    fs::set_permissions(to, fs::Permissions::from_mode(0o700)).unwrap();
    for name in names(from) {
        fs::copy(from.join(&name), to.join(&name)).unwrap();
    }
}

/// A folder as a killed spyc leaves it in `dest`: what a copy there had, half of
/// its file copied.
fn left_by_a_killed_spyc(tmp: &Path, from: &Path, dest: &Path) -> PathBuf {
    let aside = tmp.join("aside");
    let at = Rc::new(RefCell::new(PathBuf::new()));
    halfway({
        let (at, aside, dest) = (Rc::clone(&at), aside.clone(), dest.to_path_buf());
        move || {
            *at.borrow_mut() = apart_in(&dest).unwrap();
            copy_folder(&at.borrow(), &aside);
            Err(io::ErrorKind::StorageFull.into())
        }
    });
    assert!(copy_selection_to(&[from], dest).is_err());
    let at = at.borrow().clone();
    assert!(!at.exists(), "the copy that failed left its own");
    fs::rename(aside, &at).unwrap();
    at
}

#[test]
fn what_a_killed_spyc_left_goes_with_the_next_copy_there() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    left_by_a_killed_spyc(tmp.path(), &from, &dest);
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt"]);
}

/// A purge looks above the trash, past the folders that aren't there yet. `harness_tests`
/// has it by keys, on Linux.
#[test]
fn what_a_killed_first_purge_left_above_the_trash_goes() {
    for made in ["home/.local/share/Trash", "home/.local", "home"] {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        let home = tmp.path().join("home");
        fs::create_dir_all(tmp.path().join(made)).unwrap();
        let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
        fs::rename(&left, home.join(left.file_name().unwrap())).unwrap();
        fs::create_dir(home.join(".spyc-copy-theirs")).unwrap();
        let before = names(&home).len();
        take_what_purges_left(&home.join(".local/share/Trash"));
        let after = names(&home);
        assert_eq!(after.len(), before - 1, "{made}: {after:?}");
        assert!(after.contains(&".spyc-copy-theirs".to_string()), "{made}");
    }
}

/// Another purge that runs, a folder of the user's with such a name, one with a file of
/// theirs in it, another machine's and what a link leads to all stay.
#[test]
fn a_purge_takes_only_what_a_killed_one_left() {
    let tmp = tempdir().unwrap();
    let home = tmp.path().join("home");
    let folder = |at: &Path, says: Option<&[u8]>| {
        fs::create_dir_all(at.join("tree")).unwrap();
        fs::write(at.join("tree/a.txt"), NEW).unwrap();
        if let Some(says) = says {
            fs::write(at.join("spyc-copies-here"), says).unwrap();
        }
    };
    let ours = apart::what_a_mark_says();
    let named = |name: &str| home.join(name);
    folder(&named(".spyc-copy-noMark"), None);
    folder(&named(".spyc-copy-theirs"), Some(&ours));
    fs::write(named(".spyc-copy-theirs").join("notes.txt"), NEW).unwrap();
    folder(
        &named(".spyc-copy-farOff"),
        Some(b"spyc on another-machine\n"),
    );
    folder(&tmp.path().join("led-to"), Some(&ours));
    std::os::unix::fs::symlink(tmp.path().join("led-to"), named(".spyc-copy-a1Link")).unwrap();
    let elsewhere = crate::signals_elsewhere::SignalsElsewhere::now();
    let mut runs = Apart::default();
    let tree = runs.for_a_tree(&home, &elsewhere).unwrap();
    fs::write(tree.join("half.txt"), NEW).unwrap();
    let before = names(&home);
    assert_eq!(before.len(), 5, "premise: {before:?}");
    folder(&named(".spyc-copy-killed"), Some(&ours));

    take_what_purges_left(&home.join("Trash"));
    assert_eq!(names(&home), before);
    assert!(tree.join("half.txt").exists());
    assert!(tmp.path().join("led-to/tree/a.txt").exists());
    for name in ["noMark", "theirs", "farOff"] {
        let at = named(&format!(".spyc-copy-{name}/tree/a.txt"));
        assert!(at.exists(), "{name}");
    }
}

/// Left in a folder within the one copied to, where the same copy goes again.
#[test]
fn what_a_killed_spyc_left_further_down_goes_with_the_next_copy_there() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    left_by_a_killed_spyc(tmp.path(), &from, &dest);
    let (folder, again) = (from.parent().unwrap(), tmp.path().join("again"));
    fs::create_dir(&again).unwrap();
    fs::rename(&dest, again.join("from")).unwrap();
    copy_selection_to(&[folder], &again).unwrap();
    assert_eq!(names(&again.join("from")), ["a.txt"]);
}

/// What a killed spyc's restore had unpacked in `left`: a read-only folder with a
/// file, and a link to `elsewhere`. The file.
fn with_a_tree(left: &Path, elsewhere: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let _ = fs::remove_file(left.join("new"));
    let closed = left.join("tree/folder/closed");
    fs::create_dir_all(&closed).unwrap();
    fs::write(closed.join("b.txt"), OLD).unwrap();
    std::os::unix::fs::symlink(elsewhere, left.join("tree/folder/link")).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o555)).unwrap();
    closed.join("b.txt")
}

/// The folder a link in it leads to stays.
#[test]
fn a_tree_a_killed_spyc_left_goes_with_the_next_copy_there() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
    let elsewhere = tmp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("c.txt"), OLD).unwrap();
    with_a_tree(&left, &elsewhere);
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt"]);
    assert_eq!(names(&elsewhere), ["c.txt"]);
}

#[test]
fn what_is_copied_out_of_a_tree_a_killed_spyc_left_arrives() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
    let file = with_a_tree(&left, tmp.path());
    copy_selection_to(&[&file], &dest).unwrap();
    assert_eq!(fs::read_to_string(dest.join("b.txt")).unwrap(), OLD);
    assert!(file.exists(), "it was a copy");
    // So that the test's own folder can go.
    let closed = file.parent().unwrap();
    fs::set_permissions(closed, fs::Permissions::from_mode(0o755)).unwrap();
}

/// One whose part of a file is itself copied, to be rescued, or is picked with
/// others: it isn't removed first.
#[test]
fn what_is_copied_out_of_a_killed_spycs_folder_arrives() {
    for others_first in [false, true] {
        let tmp = tempdir().unwrap();
        let (from, dest) = over_another(tmp.path());
        let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
        let part = left.join("new");
        let half = fs::read_to_string(&part).unwrap();
        let sources: &[&Path] = if others_first {
            &[&from, &part]
        } else {
            &[&part]
        };
        copy_selection_to(sources, &dest).unwrap();
        assert_eq!(fs::read_to_string(dest.join("new")).unwrap(), half);
        assert_eq!(fs::read_to_string(&part).unwrap(), half, "it was a copy");
    }
}

/// One with something in it that can't go keeps its mark, so that a later copy,
/// once it can, removes it.
#[test]
fn a_folder_that_cant_go_keeps_its_mark() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
    fs::remove_file(left.join("new")).unwrap();
    fs::create_dir(left.join("new")).unwrap();
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&left), ["new", "spyc-copies-here"]);
    fs::remove_dir(left.join("new")).unwrap();
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt"]);
}

/// Have the next folder of spyc's own to go hold what NFS makes of a file that is removed
/// and still open, spyc's mark here: another name, there until the last who has it open
/// lets it go. Whether it has gone.
fn as_on_nfs(folder: impl FnOnce() -> PathBuf + 'static) -> Rc<Cell<bool>> {
    let gone = Rc::new(Cell::new(false));
    let went = Rc::clone(&gone);
    meanwhile("copy.folder-going", move || {
        let at = folder();
        let mark = File::open(at.join("spyc-copies-here")).unwrap();
        let other = at.join(".nfs0001");
        fs::write(&other, "").unwrap();
        meanwhile("copy.mark-closed", move || {
            let free = flock(&mark, FlockOperation::NonBlockingLockExclusive);
            assert_eq!(free, Ok(()), "the mark is held still");
            fs::remove_file(other).unwrap();
            went.set(true);
        });
    });
    gone
}

/// Every copy to NFS would leave its folder there else.
#[test]
fn a_copys_folder_goes_where_an_open_file_keeps_a_name() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let gone = as_on_nfs({
        let dest = dest.clone();
        move || apart_in(&dest).unwrap()
    });
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt"]);
    assert!(gone.get(), "premise: it was in the folder");
}

#[test]
fn what_a_killed_spyc_left_goes_where_an_open_file_keeps_a_name() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
    let gone = as_on_nfs(move || left);
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt"]);
    assert!(gone.get(), "premise: it was in the folder");
}

/// Another copy's, that still runs, stays, and so does its file.
#[test]
fn the_folder_of_a_copy_still_running_stays() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let other = tmp.path().join("b.txt");
    fs::write(&other, "another\n").unwrap();
    halfway({
        let dest = dest.clone();
        move || {
            let running = apart_in(&dest).unwrap();
            let had = names(&running);
            copy_selection_to(&[&other], &dest)?;
            assert_eq!(apart_in(&dest), Some(running.clone()));
            assert_eq!(names(&running), had);
            Ok(())
        }
    });
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt", "b.txt"]);
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
}

/// One another copy has just made stays too: its mark is held before it is one.
#[test]
fn a_folder_just_made_by_another_copy_stays() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let other = tmp.path().join("b.txt");
    fs::write(&other, "another\n").unwrap();
    apart::meanwhile("copy.mark-held", {
        let dest = dest.clone();
        move || copy_selection_to(&[&other], &dest).unwrap()
    });
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&dest), ["a.txt", "b.txt"]);
    assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
}

/// What only looks like one spyc left is the user's: a file, a link, a folder with
/// nothing of spyc's in it, one with a file more and one of another name.
#[test]
fn what_isnt_spycs_stays() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
    let at = |name: &str| dest.join(name);
    fs::write(at(".spyc-copy-aaaaaa"), OLD).unwrap();
    fs::create_dir(at(".spyc-copy-bbbbbb")).unwrap();
    fs::create_dir(at(".spyc-copy-cccccc")).unwrap();
    fs::write(at(".spyc-copy-cccccc/new"), OLD).unwrap();
    copy_folder(&left, &at(".spyc-copy-dddddd"));
    fs::write(at(".spyc-copy-dddddd/notes.txt"), OLD).unwrap();
    copy_folder(&left, &at(".spyc-copy-of-mine"));
    let elsewhere = tmp.path().join("elsewhere");
    fs::rename(&left, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, at(".spyc-copy-eeeeee")).unwrap();
    let all = || {
        let within = |name: &str| names(&dest.join(name));
        [
            names(&dest),
            within(".spyc-copy-cccccc"),
            within(".spyc-copy-dddddd"),
            within(".spyc-copy-of-mine"),
            names(&elsewhere),
        ]
    };
    let had = all();
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(all(), had);
}

/// Machines may share a disk, and one's lock not show to the next: only this
/// machine's are looked at.
#[test]
fn what_another_machine_is_copying_stays() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
    let had = names(&left);
    let mark = had.iter().find(|name| *name != "new").expect("a mark");
    fs::write(left.join(mark), "spyc on another-machine\n").unwrap();
    copy_selection_to(&[&from], &dest).unwrap();
    assert_eq!(names(&left), had);
}

/// Links that lead one to the next are followed to the last, and stay.
#[test]
fn a_copy_over_a_chain_of_links_goes_where_the_last_leads() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let far = tmp.path().join("far");
    fs::create_dir(&far).unwrap();
    fs::rename(dest.join("a.txt"), far.join("c.txt")).unwrap();
    std::os::unix::fs::symlink("../far/b.txt", dest.join("a.txt")).unwrap();
    std::os::unix::fs::symlink("c.txt", far.join("b.txt")).unwrap();
    copy_selection_to(&[&from], &dest).unwrap();
    assert!(dest.join("a.txt").is_symlink() && far.join("b.txt").is_symlink());
    assert_eq!(fs::read_to_string(far.join("c.txt")).unwrap(), NEW);
    assert_eq!(names(&far), ["b.txt", "c.txt"]);
}

/// With each file copied by half, note which of `left` it is made in, and see to
/// the next.
fn note_each(left: Vec<PathBuf>, seen: Rc<RefCell<Vec<PathBuf>>>) {
    halfway(move || {
        let (here, others): (Vec<_>, Vec<_>) = left
            .into_iter()
            .partition(|folder| apart_in(folder).is_some());
        assert_eq!(here.len(), 1, "made in {here:?}");
        seen.borrow_mut().extend(here);
        note_each(others, seen);
        Ok(())
    });
}

/// Each file of a folder is made in the folder it goes to, one that a link takes
/// elsewhere too: a file can't be renamed to another disk.
#[test]
fn each_file_is_made_in_the_folder_it_goes_to() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let (from, over) = (from.parent().unwrap(), dest.join("from"));
    let far = tmp.path().join("far");
    for folder in [&from.join("sub"), &over, &over.join("sub"), &far] {
        fs::create_dir(folder).unwrap();
    }
    fs::write(from.join("b.txt"), NEW).unwrap();
    fs::write(from.join("sub/c.txt"), NEW).unwrap();
    std::os::unix::fs::symlink("../../far/b.txt", over.join("b.txt")).unwrap();
    let mut folders = vec![over.clone(), over.join("sub"), far.clone()];
    let seen = Rc::default();
    note_each(folders.clone(), Rc::clone(&seen));
    let copied = copy_selection_to(&[from], &dest);
    HALFWAY.take();
    copied.unwrap();
    let mut seen = seen.take();
    seen.sort();
    folders.sort();
    assert_eq!(seen, folders);
    assert_eq!(names(&far), ["b.txt"]);
}

/// All that can still fail for a file that replaces one, its owner, its group and
/// its bytes on the disk, is done before it takes the old one's place.
#[test]
fn a_file_takes_the_old_ones_place_last() {
    let tmp = tempdir().unwrap();
    let (from, dest) = over_another(tmp.path());
    let steps = steps_of(|| copy_selection_to(&[&from], &dest).unwrap());
    assert_eq!(steps, [Step::FileSynced, Step::Renamed]);
}

#[cfg(target_os = "macos")]
mod kept_in_place {
    use super::*;
    use crate::fork_lock::Fork as _;
    use std::os::macos::fs::MetadataExt as _;

    fn run(tool: &str, args: &[&str], at: &Path) {
        let mut command = std::process::Command::new(crate::fork_lock::tool(tool));
        let done = command.args(args).arg(at).fork_status().unwrap();
        assert!(done.success(), "{tool} {args:?} {}", at.display());
    }

    /// Lets everything in a test's folder go, so that the folder can.
    struct LetGo(PathBuf);

    impl Drop for LetGo {
        fn drop(&mut self) {
            run("chflags", &["-R", "nouchg,nouappnd"], &self.0);
            run("chmod", &["-R", "-N"], &self.0);
        }
    }

    fn flags(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().st_flags()
    }

    /// Finder's Locked, and an append-only file: the copy arrives with the flag, as
    /// the system's own has it, and nothing is left beside it.
    #[test]
    fn a_locked_file_is_copied() {
        for flag in ["uchg", "uappnd"] {
            let tmp = tempdir().unwrap();
            let _let_go = LetGo(tmp.path().to_path_buf());
            let (from, dest) = over_another(tmp.path());
            run("chflags", &[flag], &from);
            let plain = tmp.path().join("plain");
            fs::copy(&from, &plain).unwrap();
            copy_selection_to(&[&from], &dest.join("b.txt")).unwrap();
            copy_selection_to(&[&from], &dest).unwrap();
            assert_eq!(names(&dest), ["a.txt", "b.txt"], "{flag}");
            for name in ["a.txt", "b.txt"] {
                let at = dest.join(name);
                assert_eq!(fs::read_to_string(&at).unwrap(), NEW, "{flag}");
                assert_eq!(flags(&at), flags(&plain), "{flag}, {name}");
            }
        }
    }

    /// One in a folder doesn't stop the others.
    #[test]
    fn a_folder_with_a_locked_file_is_copied_whole() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        let folder = from.parent().unwrap();
        fs::write(folder.join("b.txt"), NEW).unwrap();
        run("chflags", &["uchg"], &from);
        copy_selection_to(&[folder], &dest).unwrap();
        assert_eq!(names(&dest.join("from")), ["a.txt", "b.txt"]);
    }

    /// The copy of a locked file that fails leaves nothing either.
    #[test]
    fn a_locked_files_copy_that_fails_leaves_nothing() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        halfway({
            let dest = dest.clone();
            move || {
                let new = apart_in(&dest).unwrap().join("new");
                run("chflags", &["uchg"], &new);
                Err(io::ErrorKind::StorageFull.into())
            }
        });
        assert!(copy_selection_to(&[&from], &dest).is_err());
        assert_eq!(names(&dest), ["a.txt"]);
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), OLD);
    }

    /// What a killed spyc left of one goes too.
    #[test]
    fn what_a_killed_spyc_left_of_a_locked_file_goes() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        let left = left_by_a_killed_spyc(tmp.path(), &from, &dest);
        run("chflags", &["uchg"], &left.join("new"));
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(names(&dest), ["a.txt"]);
    }

    /// The entries of `path`'s ACL, a line each.
    fn acl(path: &Path) -> Vec<String> {
        let mut command = std::process::Command::new(crate::fork_lock::tool("ls"));
        let said = command.arg("-lde").arg(path).fork_output().unwrap();
        let said = String::from_utf8_lossy(&said.stdout).into_owned();
        said.lines().skip(1).map(str::to_owned).collect()
    }

    /// A folder whose ACL gives every file made in it one that denies its removal:
    /// the copy arrives, with that ACL as any file made there.
    #[test]
    fn a_copy_into_a_folder_that_denies_removal_arrives() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        let denies = "everyone deny delete,file_inherit,directory_inherit";
        run("chmod", &["+a", denies], &dest);
        let plain = dest.join("plain");
        fs::copy(&from, &plain).unwrap();
        assert!(acl(&plain).concat().contains("deny delete"), "premise");
        copy_selection_to(&[&from], &dest.join("b.txt")).unwrap();
        copy_selection_to(&[&from], &dest).unwrap();
        assert_eq!(names(&dest), ["a.txt", "b.txt", "plain"]);
        assert_eq!(acl(&dest.join("b.txt")), acl(&plain));
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), NEW);
    }

    /// A file's own ACL that denies its removal, and its resource fork.
    #[test]
    fn a_file_with_an_acl_and_a_resource_fork_is_copied() {
        let tmp = tempdir().unwrap();
        let _let_go = LetGo(tmp.path().to_path_buf());
        let (from, dest) = over_another(tmp.path());
        run("chmod", &["+a", "everyone deny delete"], &from);
        let fork = |of: &Path| of.join("..namedfork/rsrc");
        fs::write(fork(&from), "its fork\n").unwrap();
        copy_selection_to(&[&from], &dest).unwrap();
        copy_selection_to(&[&from], &dest.join("b.txt")).unwrap();
        assert_eq!(names(&dest), ["a.txt", "b.txt"]);
        for name in ["a.txt", "b.txt"] {
            let at = dest.join(name);
            assert_eq!(fs::read_to_string(&at).unwrap(), NEW);
            assert_eq!(fs::read_to_string(fork(&at)).unwrap(), "its fork\n");
        }
    }
}

/// Several spycs that copy one tree over another at the same time: each file there is
/// the old one or the new one at every moment, whole, and none of their folders stays.
#[test]
fn copies_of_one_tree_at_once_leave_it_whole_and_nothing_else() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const FILES: usize = 12;
    let long = |c: &str| c.repeat(200_000);
    let (old, new) = (long("o"), long("n"));
    let tmp = tempdir().unwrap();
    let (tree, dest) = (tmp.path().join("tree"), tmp.path().join("dest"));
    let there = dest.join("tree");
    for (at, text) in [(&tree, &new), (&there, &old)] {
        fs::create_dir_all(at.join("under")).unwrap();
        for n in 0..FILES {
            fs::write(at.join(format!("{n}")), text).unwrap();
            fs::write(at.join(format!("under/{n}")), text).unwrap();
        }
    }
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                for n in 0..FILES {
                    let read = fs::read_to_string(there.join(format!("{n}"))).unwrap();
                    assert!(read == old || read == new, "a part of {n}");
                }
            }
        });
        let copy = || {
            for _ in 0..5 {
                // On a disk that gives a freed inode number again, a copy can take a
                // file of another for its own, and skips it (#2920).
                if let Err(e) = copy_selection_to(&[&tree], &dest) {
                    assert!(e.to_string().contains("is in its place"), "{e}");
                }
            }
        };
        let copies = [(); 4].map(|()| scope.spawn(copy));
        let copied = copies.map(std::thread::ScopedJoinHandle::join);
        done.store(true, Ordering::Relaxed);
        reader.join().unwrap();
        assert!(copied.iter().all(Result::is_ok), "a copy failed");
    });
    assert_eq!(names(&dest), ["tree"]);
    assert_eq!(names(&there), names(&tree));
    assert_eq!(names(&there.join("under")), names(&tree.join("under")));
    for n in 0..FILES {
        for at in [format!("{n}"), format!("under/{n}")] {
            assert!(fs::read_to_string(there.join(&at)).unwrap() == new, "{at}");
        }
    }
}
