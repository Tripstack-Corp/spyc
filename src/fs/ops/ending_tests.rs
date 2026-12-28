//! A spyc that ends in the middle of a copy leaves no folder of it, at whatever
//! moment. A signal ends the process, so each copy runs in one of its own: this test
//! binary again, running [`a_copying_process`] alone.

use super::apart::meanwhile;
use super::*;
use crate::fork_lock::Fork as _;
use crate::signals_elsewhere::SignalsElsewhere;
use libc::{SIGHUP, SIGTERM};
use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

/// Which copy the process makes, and the folder it makes it in.
const CASE: &str = "SPYC_ENDING_COPY";
const AT: &str = "SPYC_ENDING_COPY_AT";

/// Has the process wait for its folder for as long as it takes, but in a case that is
/// about the second it waits at most.
const UNTIMED: &str = "SPYC_END_UNTIMED";
const NEVER_GOES: &str = "never goes";

/// The one case whose copy makes the folders its files go to.
const IN_NEW: &str = "a quit, in a new folder";

/// Long enough for a handler that doesn't wait to have ended the process.
const A_WHILE: Duration = Duration::from_millis(100);

/// To the process: any of its threads takes it.
fn signal(signal: libc::c_int) {
    // SAFETY: plain system calls.
    unsafe { libc::kill(libc::getpid(), signal) };
}

/// To this thread.
fn signal_here(signal: libc::c_int) {
    // SAFETY: a plain call.
    unsafe { libc::raise(signal) };
}

/// Every folder a copy makes its files in, wherever under `dir`.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(".spyc-copy-")
        {
            found.push(entry.path());
        } else if entry.path().is_dir() {
            found.extend(folders(&entry.path()));
        }
    }
    found
}

/// A file more in the copy's folder, which can't go then.
fn one_more_in(dest: &Path) -> (PathBuf, PathBuf) {
    let folder = folders(dest).pop().expect("a copy runs");
    let more = folder.join("more");
    fs::write(&more, "").unwrap();
    (folder, more)
}

/// Signals sent while the folder can't go, since a file more is in it, which goes
/// at last.
fn while_it_cant_go(dest: &Path, signals: &[libc::c_int]) {
    let _elsewhere = SignalsElsewhere::now();
    let (folder, more) = one_more_in(dest);
    signal(signals[0]);
    crate::patience::until("the handler is at it", Duration::from_millis(1), || {
        !folder.join("spyc-copies-here").exists()
    });
    for next in &signals[1..] {
        signal(*next);
    }
    std::thread::sleep(A_WHILE);
    fs::remove_file(more).unwrap();
    std::thread::sleep(crate::patience::HANG_GUARD);
}

/// Any lock that spyc's threads share, the one for memory among them.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The signal comes to a thread that has a lock, halfway in the restore, which wants
/// it next.
fn with_a_lock_held() {
    let (halfway, at_it) = std::sync::mpsc::channel();
    let (locked, held) = std::sync::mpsc::channel();
    // Started here, where nothing keeps the signals off.
    std::thread::spawn(move || {
        at_it.recv().unwrap();
        let has_it = LOCK.lock().unwrap();
        locked.send(()).unwrap();
        signal_here(SIGHUP);
        drop(has_it);
    });
    std::thread::spawn(|| {
        std::thread::sleep(crate::patience::HANG_GUARD);
        eprintln!("panicked: the restore waits for good");
        // SAFETY: `_exit` runs nothing more.
        unsafe { libc::_exit(1) }
    });
    meanwhile("restore.halfway", move || {
        halfway.send(()).unwrap();
        held.recv().unwrap();
        drop(LOCK.lock().unwrap());
    });
}

/// Have the copy of `case` end spyc as it gets to a moment.
fn end_it(case: &str, dest: PathBuf) {
    match case {
        "made" => meanwhile("copy.folder-made", || {
            signal(SIGHUP);
            std::thread::sleep(A_WHILE);
        }),
        "made, itself" => meanwhile("copy.folder-made", || signal_here(SIGHUP)),
        "going" => meanwhile("copy.folder-going", || {
            signal(SIGHUP);
            std::thread::sleep(A_WHILE);
        }),
        "going, itself" => meanwhile("copy.folder-going", || signal_here(SIGHUP)),
        "copied, itself" => halfway(|| {
            signal_here(SIGHUP);
            Ok(())
        }),
        "one signal" => halfway(move || {
            while_it_cant_go(&dest, &[SIGHUP]);
            Ok(())
        }),
        "more signals" => halfway(move || {
            while_it_cant_go(&dest, &[SIGHUP, SIGTERM, SIGHUP, SIGTERM]);
            Ok(())
        }),
        "never goes, a signal" => halfway(move || {
            let _elsewhere = SignalsElsewhere::now();
            one_more_in(&dest);
            signal(SIGHUP);
            std::thread::sleep(crate::patience::HANG_GUARD);
            panic!("the signal waits for good");
        }),
        "never goes, a quit" => halfway(move || {
            one_more_in(&dest);
            std::thread::spawn(|| {
                end_running();
                // SAFETY: `_exit` runs nothing more.
                unsafe { libc::_exit(0) }
            });
            std::thread::sleep(crate::patience::HANG_GUARD);
            panic!("the quit waits for good");
        }),
        "closed" => halfway(move || {
            let folder = folders(&dest).pop().expect("a copy runs");
            let closed = fs::Permissions::from_mode(0o555);
            fs::set_permissions(folder.parent().unwrap(), closed)?;
            signal(SIGHUP);
            std::thread::sleep(crate::patience::HANG_GUARD);
            Ok(())
        }),
        "no room" => halfway(move || {
            let made = folders(&dest).pop().expect("a copy runs");
            assert!(made.is_file(), "premise: {}", made.display());
            signal(SIGHUP);
            std::thread::sleep(crate::patience::HANG_GUARD);
            Ok(())
        }),
        #[cfg(target_os = "macos")]
        "beside" | "undeletable" => {
            let denies = match case {
                "beside" => "everyone deny add_subdirectory,delete_child",
                _ => "everyone deny delete_child",
            };
            for at in [dest.join("from/sub"), dest.join("from")] {
                fs::create_dir_all(&at).unwrap();
                let mut chmod = std::process::Command::new(crate::fork_lock::tool("chmod"));
                chmod.args(["+a", denies]);
                assert!(chmod.arg(&at).fork_status().unwrap().success());
            }
            let beside = case == "beside";
            halfway(move || {
                let made = folders(&dest).pop().expect("a copy runs");
                assert_eq!(made.is_file(), beside, "premise: {}", made.display());
                signal(SIGHUP);
                std::thread::sleep(crate::patience::HANG_GUARD);
                Ok(())
            });
        }
        "a child" => halfway(move || {
            let before = folders(&dest);
            // SAFETY: the child calls nothing but the handler, whose calls are all
            // ones a child of many threads may make, and which ends it.
            let child = unsafe { libc::fork() };
            if child == 0 {
                signal_here(SIGTERM);
            }
            let mut status = 0;
            // SAFETY: `status` is there to be written.
            assert_eq!(unsafe { libc::waitpid(child, &raw mut status, 0) }, child);
            assert_eq!(libc::WEXITSTATUS(status), 128 + SIGTERM, "premise");
            assert_eq!(folders(&dest), before);
            Err(io::Error::other("seen"))
        }),
        "a quit" => meanwhile("copy.folder-going", || {
            end_running();
            // The process goes before the copy does.
            halfway(|| {
                // SAFETY: `_exit` runs nothing more.
                unsafe { libc::_exit(0) }
            });
        }),
        "a quit, halfway" => halfway(|| {
            // Not on this thread, whose file is still to be copied.
            std::thread::spawn(|| {
                end_running();
                // SAFETY: `_exit` runs nothing more.
                unsafe { libc::_exit(0) }
            });
            std::thread::sleep(crate::patience::HANG_GUARD);
            Ok(())
        }),
        "opened, itself" => meanwhile("folder.opened", || signal_here(SIGHUP)),
        IN_NEW => meanwhile("copy.looked", end_running),
        "restoring" => meanwhile("restore.halfway", || {
            signal(SIGHUP);
            std::thread::sleep(A_WHILE);
        }),
        "restoring, a lock held" => with_a_lock_held(),
        "restoring, itself" => meanwhile("restore.halfway", || signal_here(SIGHUP)),
        "restored" => meanwhile("copy.folder-going", || {
            signal(SIGHUP);
            std::thread::sleep(A_WHILE);
        }),
        "restoring, a quit" => meanwhile("restore.halfway", || {
            // Not on this thread, which it waits for.
            std::thread::spawn(|| {
                end_running();
                // SAFETY: `_exit` runs nothing more.
                unsafe { libc::_exit(0) }
            });
            std::thread::sleep(A_WHILE);
        }),
        _ => panic!("{case}"),
    }
}

/// How many files the restored folder has, and what each holds.
const RESTORED: usize = 40;
const EACH: usize = 8 * 1024;

/// Not a test of its own: the process that [`left_by_a_restore`] runs.
#[test]
fn a_restoring_process() {
    let (Ok(case), Some(at)) = (std::env::var(CASE), std::env::var_os(AT)) else {
        return;
    };
    crate::terminal::install_signal_handlers();
    let at = PathBuf::from(at);
    let restored = std::thread::spawn(move || {
        let mut tar = tar::Builder::new(Vec::new());
        for n in 0..RESTORED {
            let mut header = tar::Header::new_gnu();
            header.set_size(EACH as u64);
            header.set_mode(0o644);
            let name = format!("from/{n}/a.txt");
            let text = [b'x'; EACH];
            tar.append_data(&mut header, name, &text[..]).unwrap();
        }
        let tar = tar.into_inner().unwrap();
        end_it(&case, at.join("dest"));
        let done = unpack_new(&tar[..], "from", &at.join("dest"));
        // The process ends under it.
        std::thread::sleep(crate::patience::HANG_GUARD);
        done
    });
    panic!("nothing ended the restore: {:?}", restored.join().unwrap());
}

/// What is in the folder a restore was going to, once its process ended as `case`
/// says, and its exit status.
fn left_by_a_restore(case: &str) -> (Vec<String>, Option<i32>) {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "fs::ops::ending_tests::a_restoring_process"])
        .args(["--nocapture", "--test-threads=1"])
        .env(UNTIMED, "1")
        .env(CASE, case)
        .env(AT, tmp.path())
        .fork_output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!said.contains("panicked"), "{case}: {said}");
    if dest.join("from").exists() {
        let arrived = super::tests::names(&dest.join("from"));
        assert_eq!(arrived.len(), RESTORED, "{case}: a part of it");
    }
    (super::tests::names(&dest), out.status.code())
}

#[test]
fn a_restore_cut_short_leaves_nothing() {
    assert_eq!(left_by_a_restore("restoring"), (vec![], BY_HANGUP));
}

/// The handler leaves the end to the restore, so that the thread it stopped goes on and
/// lets its lock go.
#[test]
fn a_restore_cut_short_never_waits_for_the_thread_the_signal_stopped() {
    let left = left_by_a_restore("restoring, a lock held");
    assert_eq!(left, (vec![], BY_HANGUP));
}

/// The handler would wait there for the thread it stopped: the signal waits instead,
/// until the restore is done.
#[test]
fn a_signal_to_the_restore_itself_waits_for_it() {
    let left = left_by_a_restore("restoring, itself");
    assert_eq!(left, (vec!["from".to_string()], BY_HANGUP));
}

#[test]
fn a_restore_cut_short_by_a_quit_leaves_nothing() {
    assert_eq!(left_by_a_restore("restoring, a quit"), (vec![], Some(0)));
}

/// Its tree has just been moved in, and its folder is still to go.
#[test]
fn a_restore_that_has_arrived_leaves_only_what_it_brought() {
    let left = left_by_a_restore("restored");
    assert_eq!(left, (vec!["from".to_string()], BY_HANGUP));
}

/// Not a test of its own: the process that [`left_by`] runs.
#[test]
fn a_copying_process() {
    let (Ok(case), Some(at)) = (std::env::var(CASE), std::env::var_os(AT)) else {
        return;
    };
    crate::terminal::install_signal_handlers();
    let at = PathBuf::from(at);
    let copied = std::thread::spawn(move || {
        end_it(&case, at.join("dest"));
        copy_selection_to(&[&at.join("from")], &at.join("dest"))
    });
    assert!(copied.join().unwrap().is_err(), "nothing ended the copy");
}

/// The folders left by the process that copies a folder with a file and another
/// folder in it, ended as `case` says, with its exit status.
fn left_by(case: &str) -> (Vec<PathBuf>, Option<i32>) {
    left_by_a_copy_in(tempfile::tempdir().unwrap().path(), case)
}

/// [`left_by`], both folders in `tmp`.
fn left_by_a_copy_in(tmp: &Path, case: &str) -> (Vec<PathBuf>, Option<i32>) {
    let from = tmp.join("from");
    fs::create_dir_all(from.join("sub")).unwrap();
    // Folders that are there already have a folder of the copy's made in them.
    let there = if case == IN_NEW {
        "dest"
    } else {
        "dest/from/sub"
    };
    fs::create_dir_all(tmp.join(there)).unwrap();
    fs::write(from.join("a.txt"), "all of it\n").unwrap();
    fs::write(from.join("sub/b.txt"), "all of it\n").unwrap();
    ended_by(tmp, case)
}

/// [`left_by_a_copy_in`], with the folders there already.
fn ended_by(tmp: &Path, case: &str) -> (Vec<PathBuf>, Option<i32>) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "fs::ops::ending_tests::a_copying_process"])
        .args(["--nocapture", "--test-threads=1"])
        .envs((!case.starts_with(NEVER_GOES)).then_some((UNTIMED, "1")))
        .env(CASE, case)
        .env(AT, tmp)
        .fork_output()
        .unwrap();
    for file in ["a.txt", "sub/b.txt"] {
        let arrived = fs::read_to_string(tmp.join("dest/from").join(file));
        assert!(
            arrived.is_err() || arrived.unwrap() == "all of it\n",
            "{file}"
        );
    }
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!said.contains("panicked"), "{case}: {said}");
    (folders(&tmp.join("dest")), out.status.code())
}

const BY_HANGUP: Option<i32> = Some(128 + SIGHUP);

#[test]
fn a_folder_being_made_goes_with_a_closed_terminal() {
    assert_eq!(left_by("made"), (vec![], BY_HANGUP));
}

/// The handler may run on any thread, the copy's too, which it can't wait for.
#[test]
fn a_folder_goes_when_the_signal_comes_to_the_copy_itself() {
    for case in ["made, itself", "copied, itself", "going, itself"] {
        assert_eq!(left_by(case), (vec![], BY_HANGUP), "{case}");
    }
}

#[test]
fn a_folder_being_dropped_goes_with_a_closed_terminal() {
    assert_eq!(left_by("going"), (vec![], BY_HANGUP));
}

/// The copy may be making a file in it: it is tried until it goes.
#[test]
fn a_folder_that_cant_go_yet_goes_once_it_can() {
    assert_eq!(left_by("one signal"), (vec![], BY_HANGUP));
}

/// A disk that doesn't answer holds up neither a signal nor a quit for good.
#[test]
fn a_folder_that_never_goes_is_left_after_a_second() {
    for (case, status) in [
        ("never goes, a signal", BY_HANGUP),
        ("never goes, a quit", Some(0)),
    ] {
        let (left, ended) = left_by(case);
        assert_eq!((left.len(), ended), (1, status), "{case}");
    }
}

/// One that can't go at all, as its place was closed to writing, keeps its mark, and
/// goes with a later copy.
#[test]
fn a_folder_that_cant_go_as_spyc_ends_goes_with_a_later_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let (left, status) = left_by_a_copy_in(tmp.path(), "closed");
    assert_eq!((left.len(), status), (1, BY_HANGUP), "{left:?}");
    let within = left[0].parent().unwrap();
    fs::set_permissions(within, fs::Permissions::from_mode(0o755)).unwrap();
    copy_selection_to(&[&tmp.path().join("from")], &tmp.path().join("dest")).unwrap();
    assert_eq!(folders(&tmp.path().join("dest")), [] as [PathBuf; 0]);
}

/// The hidden file of a copy to a path with room for that and for no folder with the
/// mark in it.
#[test]
fn a_copy_to_a_path_too_long_for_a_folder_leaves_nothing_with_a_closed_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    // Less `/dest/from` and `/sub`, there are 24 and 20 bytes for a name.
    let deep = super::given_tests::deep(tmp.path(), libc::PATH_MAX as usize - 36);
    assert_eq!(left_by_a_copy_in(&deep, "no room"), (vec![], BY_HANGUP));
}

/// The hidden file of a copy to a folder that takes no other folder, and the folder in
/// one that lets nothing in it be removed.
#[cfg(target_os = "macos")]
#[test]
fn a_copy_to_a_narrow_folder_leaves_nothing_there_with_a_closed_terminal() {
    for case in ["beside", "undeletable"] {
        let tmp = tempfile::tempdir().unwrap();
        let left = left_by_a_copy_in(tmp.path(), case);
        let mut chmod = std::process::Command::new(crate::fork_lock::tool("chmod"));
        let chmod = chmod.args(["-R", "-N"]).arg(tmp.path());
        assert!(chmod.fork_status().unwrap().success());
        assert_eq!(left, (vec![], BY_HANGUP), "{case}");
    }
}

/// A closed window sends more than one, and a logout `SIGTERM` too.
#[test]
fn a_second_and_a_third_signal_dont_cut_the_first_short() {
    let (left, _) = left_by("more signals");
    assert_eq!(left, [] as [PathBuf; 0]);
}

/// A program spyc starts is a copy of spyc at first, handler and all, and one ended
/// just then leaves the copies alone.
#[test]
fn a_signal_to_a_child_takes_no_folder_of_its_parents() {
    assert_eq!(left_by("a child"), (vec![], Some(0)));
}

/// A copy of many files doesn't go on through them while spyc ends.
#[test]
fn a_quit_in_a_new_folder_has_no_more_files_made() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(left_by_a_copy_in(tmp.path(), IN_NEW), (vec![], Some(0)));
    let new = tmp.path().join("dest/from");
    assert!(new.is_dir(), "premise");
    for file in ["a.txt", "sub/b.txt"] {
        assert!(!new.join(file).exists(), "{file}");
    }
}

/// A read-only folder copied again onto its copy is open to its owner for that long, and
/// spyc ends before it is done. It is closed too when what spyc made its files in can't go.
#[test]
fn a_second_copy_cut_short_keeps_the_folders_mode() {
    for (case, stay, status) in [
        ("copied, itself", 0, BY_HANGUP),
        ("made, itself", 0, BY_HANGUP),
        ("opened, itself", 0, BY_HANGUP),
        ("a quit, halfway", 0, Some(0)),
        ("never goes, a signal", 1, BY_HANGUP),
        ("never goes, a quit", 1, Some(0)),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let all = ["from/sub", "from", "dest/from/sub", "dest/from"].map(|at| tmp.path().join(at));
        for folder in [&all[1], &all[3]] {
            fs::create_dir_all(folder.join("sub")).unwrap();
            for file in ["a.txt", "sub/b.txt"] {
                fs::write(folder.join(file), "all of it\n").unwrap();
            }
        }
        let set = |at: &Path, mode| {
            fs::set_permissions(at, fs::Permissions::from_mode(mode)).unwrap();
        };
        for at in &all {
            set(at, 0o555);
        }
        let (left, ended) = ended_by(tmp.path(), case);
        let modes = [&all[2], &all[3]].map(|at| {
            let there = fs::metadata(at).unwrap();
            there.permissions().mode() & 0o7777
        });
        for at in all.iter().rev() {
            set(at, 0o755);
        }
        assert_eq!((left.len(), ended), (stay, status), "{case}: {left:?}");
        assert_eq!(modes, [0o555; 2], "{case}");
    }
}

/// The copy runs on for a moment, and makes no other folder.
#[test]
fn a_quit_between_two_folders_leaves_none() {
    assert_eq!(left_by("a quit").0, [] as [PathBuf; 0]);
}
