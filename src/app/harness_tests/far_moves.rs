//! What an `M` to another disk couldn't give its copy is said in one line at its end (#2792).

use super::*;
use crate::app::file_ops::{FileOp, FileOutcome, run_file_op};
use crate::fork_lock::Fork as _;
use crate::fs::ops::nothing_is_given;
use std::path::{Path, PathBuf};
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

/// The error has the flash to itself, and the event log what wasn't kept.
#[test]
fn a_move_that_fails_has_what_it_couldnt_give_in_the_event_log() {
    let tmp = tempfile::tempdir_in("/var/tmp").unwrap();
    let elsewhere = Elsewhere::new();
    with_an_attribute(tmp.path());
    // No copy can be made of a socket.
    let _socket = std::os::unix::net::UnixListener::bind(tmp.path().join("d/s")).unwrap();
    let mut app = App::test_app(tmp.path().to_path_buf());
    let op = asked(&mut app, 'M', "d", &elsewhere.at);
    let done = nothing_is_given(|| run_file_op(op));
    let said = said(&mut app, done);
    assert!(said.contains("a socket"), "premise: {said}");
    assert!(!said.contains("not kept: "), "{said}");
    app.settle_events();
    let events: Vec<_> = app.state.events.iter().map(|e| e.text.clone()).collect();
    let noted = |event: &String| event.starts_with("not kept: the group of ");
    assert!(events.iter().any(noted), "{events:?}");
}

/// A thousand picked files, each of them without its group, make one line that is no
/// longer.
#[test]
fn a_move_of_a_thousand_says_it_as_briefly() {
    let tmp = tempfile::tempdir_in("/var/tmp").unwrap();
    let elsewhere = Elsewhere::new();
    let long = "n".repeat(200);
    let sources: Vec<_> = (0..1000)
        .map(|n| tmp.path().join(format!("{long}{n}")))
        .collect();
    for at in &sources {
        std::fs::write(at, "").unwrap();
    }
    let mut app = App::test_app(tmp.path().to_path_buf());
    let mut op = asked(&mut app, 'M', &format!("{long}0"), &elsewhere.at);
    let FileOp::Move { paths, .. } = &mut op else {
        panic!("{op:?}");
    };
    *paths = sources;
    let done = nothing_is_given(|| run_file_op(op));
    let said = said(&mut app, done);
    let (_, without) = said.split_once("; not kept: ").expect(&said);
    assert!(without.ends_with("0 and 999 more"), "{said}");
    assert!(without.len() < 80, "{said}");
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
