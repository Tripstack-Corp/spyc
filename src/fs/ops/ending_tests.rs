//! A spyc that ends in the middle of a copy leaves no folder of it, at whatever
//! moment. A signal ends the process, so each copy runs in one of its own: this test
//! binary again, running [`a_copying_process`] alone.

use super::apart::meanwhile;
use super::*;
use crate::fork_lock::Fork as _;
use crate::signals_elsewhere::SignalsElsewhere;
use libc::{SIGHUP, SIGTERM};
use std::time::Duration;

/// Which copy the process makes, and the folder it makes it in.
const CASE: &str = "SPYC_ENDING_COPY";
const AT: &str = "SPYC_ENDING_COPY_AT";

/// Long enough for a handler that doesn't wait to have ended the process, and well
/// short of the second it waits at most.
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

/// Signals sent while the folder can't go, since a file more is in it, which goes
/// at last.
fn while_it_cant_go(dest: &Path, signals: &[libc::c_int]) {
    let _elsewhere = SignalsElsewhere::now();
    let folder = folders(dest).pop().expect("a copy runs");
    let more = folder.join("more");
    fs::write(&more, "").unwrap();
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
        _ => panic!("{case}"),
    }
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
    let tmp = tempfile::tempdir().unwrap();
    let from = tmp.path().join("from");
    fs::create_dir_all(from.join("sub")).unwrap();
    fs::create_dir(tmp.path().join("dest")).unwrap();
    fs::write(from.join("a.txt"), "all of it\n").unwrap();
    fs::write(from.join("sub/b.txt"), "all of it\n").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "fs::ops::ending_tests::a_copying_process"])
        .args(["--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .env(AT, tmp.path())
        .fork_output()
        .unwrap();
    for file in ["a.txt", "sub/b.txt"] {
        let arrived = fs::read_to_string(tmp.path().join("dest/from").join(file));
        assert!(
            arrived.is_err() || arrived.unwrap() == "all of it\n",
            "{file}"
        );
    }
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!said.contains("panicked"), "{case}: {said}");
    (folders(&tmp.path().join("dest")), out.status.code())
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

/// The copy runs on for a moment, and makes no other folder.
#[test]
fn a_quit_between_two_folders_leaves_none() {
    assert_eq!(left_by("a quit").0, [] as [PathBuf; 0]);
}
