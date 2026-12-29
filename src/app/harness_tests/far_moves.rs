//! What an `M` to another disk couldn't give its copy is said in one line at its end, and a
//! `c` onto a pipe that is there never waits for someone to read it (#2792).

use super::*;
use crate::app::file_ops::{FileOp, FileOutcome, run_file_op};
use crate::fork_lock::Fork as _;
use crate::fs::ops::nothing_is_given;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use tempfile::TempDir;

/// Press `verb` with the cursor on `name`, and type `dest`: the operation it asks for.
fn asked(app: &mut App, verb: char, name: &str, dest: &Path) -> FileOp {
    app.state.refresh_listing();
    let mut rows = app.state.cur().rows.iter();
    let at = rows.position(|row| row.path.ends_with(name));
    app.state.cur_mut().cursor.index = at.unwrap_or_else(|| panic!("no {name} in the list"));
    app.handle_key(key(verb)).unwrap();
    for c in dest.to_str().unwrap().chars() {
        app.handle_key(key(c)).unwrap();
    }
    let effects = app.handle_key(KeyEvent::from(KeyCode::Enter)).unwrap();
    let mut ops = effects.into_iter().filter_map(|effect| match effect {
        Effect::FileOp(op) => Some(op),
        _ => None,
    });
    ops.next().expect("a file operation")
}

/// What spyc says of `done`.
fn said(app: &mut App, done: FileOutcome) -> String {
    app.runtime.file_results.land((app.state.active, done));
    app.apply_file_outcomes();
    app.flash_text().unwrap_or("nothing").to_string()
}

/// A folder on a disk that a temporary directory isn't on.
struct Elsewhere {
    at: PathBuf,
    /// The disk image to let go.
    image: Option<PathBuf>,
    _in: TempDir,
}

impl Elsewhere {
    #[cfg(target_os = "linux")]
    fn new() -> Self {
        let within = tempfile::tempdir_in("/dev/shm").unwrap();
        Self {
            at: within.path().to_path_buf(),
            image: None,
            _in: within,
        }
    }

    #[cfg(target_os = "macos")]
    fn new() -> Self {
        let within = tempfile::tempdir().unwrap();
        let (image, at) = (within.path().join("i.sparseimage"), within.path().join("d"));
        std::fs::create_dir(&at).unwrap();
        let make = ["create", "-quiet", "-size", "40m", "-type", "SPARSE", "-fs"];
        hdiutil(&[&make[..], &["APFS"]].concat(), &image);
        let on = at.to_str().unwrap();
        hdiutil(
            &["attach", "-quiet", "-nobrowse", "-mountpoint", on],
            &image,
        );
        Self {
            image: Some(at.clone()),
            at,
            _in: within,
        }
    }
}

impl Drop for Elsewhere {
    fn drop(&mut self) {
        if let Some(at) = &self.image {
            hdiutil(&["detach", "-quiet", "-force"], at);
        }
    }
}

fn hdiutil(args: &[&str], on: &Path) {
    let mut hdiutil = std::process::Command::new("hdiutil");
    let done = hdiutil.args(args).arg(on).fork_status();
    assert!(done.unwrap().success(), "hdiutil {args:?}");
}

/// `tmp` with a folder `d`, which has an attribute, the files `a` and `b` and a pipe.
fn with_an_attribute(tmp: &Path) {
    std::fs::create_dir(tmp.join("d")).unwrap();
    let mkfifo = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(tmp.join("d/pipe"))
        .fork_status();
    assert!(mkfifo.unwrap().success(), "mkfifo");
    for name in ["a", "b"] {
        std::fs::write(tmp.join("d").join(name), name).unwrap();
    }
    let none = rustix::fs::XattrFlags::empty();
    rustix::fs::setxattr(tmp.join("d"), "user.spyc-test", b"mine", none).unwrap();
}

#[test]
fn a_move_says_what_it_couldnt_give_in_one_line() {
    // Not `/tmp`, which may be the disk of `/dev/shm`'s kind.
    let tmp = tempfile::tempdir_in("/var/tmp").unwrap();
    let elsewhere = Elsewhere::new();
    with_an_attribute(tmp.path());
    let mut app = App::test_app(tmp.path().to_path_buf());
    let op = asked(&mut app, 'M', "d", &elsewhere.at);
    let done = nothing_is_given(|| run_file_op(op));
    let said = said(&mut app, done);
    assert!(said.starts_with("moved 1 item(s) to "), "{said}");
    let (_, without) = said.split_once("; not kept: ").expect(&said);
    let (group, attributes) = without.split_once(", ").expect(&said);
    assert!(group.starts_with("the group of "), "{said}");
    assert!(group.ends_with(" and 3 more"), "{said}");
    assert!(attributes.starts_with("the attributes of "), "{said}");
    assert!(attributes.ends_with("/d"), "{said}");
    assert!(!tmp.path().join("d").exists(), "it is moved all the same");
    for name in ["a", "b"] {
        let there = std::fs::read_to_string(elsewhere.at.join("d").join(name));
        assert_eq!(there.unwrap(), name);
    }
}

/// With all of it given nothing more is said.
#[test]
fn a_move_that_keeps_all_says_no_more() {
    let tmp = tempfile::tempdir_in("/var/tmp").unwrap();
    std::fs::write(tmp.path().join("a"), "a").unwrap();
    let elsewhere = Elsewhere::new();
    // The group it has there, so that it is one this user may give.
    let there = std::fs::metadata(&elsewhere.at).unwrap();
    let gid = std::os::unix::fs::MetadataExt::gid(&there);
    std::os::unix::fs::chown(tmp.path().join("a"), None, Some(gid)).unwrap();
    let mut app = App::test_app(tmp.path().to_path_buf());
    let op = asked(&mut app, 'M', "a", &elsewhere.at);
    let done = run_file_op(op);
    let said = said(&mut app, done);
    let want = format!("moved 1 item(s) to {}", elsewhere.at.display());
    assert_eq!(said, want);
}

/// `a.txt`, bigger than a pipe holds, copied into a folder where that is a pipe.
fn onto_a_pipe(tmp: &Path) -> (App, FileOp, String) {
    let text = "all of the file\n".repeat(20_000);
    std::fs::write(tmp.join("a.txt"), &text).unwrap();
    std::fs::create_dir(tmp.join("to")).unwrap();
    let mkfifo = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(tmp.join("to/a.txt"))
        .fork_status();
    assert!(mkfifo.unwrap().success(), "mkfifo");
    let mut app = App::test_app(tmp.to_path_buf());
    let op = asked(&mut app, 'c', "a.txt", &tmp.join("to"));
    (app, op, text)
}

#[test]
fn a_copy_onto_a_pipe_no_one_reads_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut app, op, _) = onto_a_pipe(tmp.path());
    let (done, landed) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(run_file_op(op));
    });
    let (mut outcome, every) = (None, std::time::Duration::from_millis(5));
    crate::patience::until("the copy to end with no reader", every, || {
        outcome = landed.try_recv().ok();
        outcome.is_some()
    });
    let said = said(&mut app, outcome.unwrap());
    assert!(said.contains("nothing reads"), "{said}");
    assert!(said.contains("to/a.txt"), "{said}");
}

/// One that is read gets all of the file, though it holds only a part at a time.
#[test]
fn a_copy_onto_a_pipe_that_is_read_goes_into_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut app, op, text) = onto_a_pipe(tmp.path());
    let pipe = tmp.path().join("to/a.txt");
    // Open for both, it waits for no one, and is one that reads before the copy looks.
    let mut options = std::fs::File::options();
    let mut end = options.read(true).write(true).open(pipe).unwrap();
    let mut got = vec![0; text.len()];
    let reader = std::thread::spawn(move || {
        end.read_exact(&mut got).unwrap();
        got
    });
    let done = run_file_op(op);
    let said = said(&mut app, done);
    assert!(said.starts_with("copied 1 item(s) to "), "{said}");
    assert_eq!(reader.join().unwrap(), text.as_bytes());
}
