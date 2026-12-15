//! The state helper's own steps, each by itself: the move-aside, its one
//! line on stderr, the file started after it, and a new file put in place
//! only where none is (refuter round 3's surviving mutants M52 to M55).

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;

use super::*;

/// A private folder of the test's own, held open as the helper holds one.
fn private_folder() -> (tempfile::TempDir, PathBuf, OwnedFd) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("spyc");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let fd = rustix::fs::open(
        &dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap();
    (tmp, dir, fd)
}

/// M52: the move-aside moves only the file its open saw. One another spyc
/// moved meanwhile, with a new file started in its place, stays where it is,
/// and no second aside is made.
#[test]
fn a_file_replaced_since_its_open_is_not_moved_aside() {
    let (_tmp, dir, fd) = private_folder();
    let path = dir.join("history");
    std::fs::write(&path, "seen\n").unwrap();
    let seen = rustix::fs::stat(&path).unwrap();
    std::fs::rename(&path, dir.join("history.open-to-others")).unwrap();
    std::fs::write(&path, "started anew\n").unwrap();
    set_aside(&fd, OsStr::new("history"), &path, &seen, "is a test's").unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).ok().as_deref(),
        Some("started anew\n"),
        "the file started anew was moved aside"
    );
    assert!(
        dir.join("history.open-to-others.2")
            .symlink_metadata()
            .is_err(),
        "a second aside was made"
    );
}

/// M53: a line about a file is said once a run, however often it is found.
#[test]
fn a_line_about_a_file_is_said_once_a_run() {
    let path = Path::new("/nowhere/a-line-said-once");
    assert!(say_once(path, "spyc: a test's line, said once"));
    assert!(
        !say_once(path, "spyc: a test's line, said once"),
        "said a second time"
    );
}

/// M54: the file started after a move-aside is used only when it is closed
/// to others: one another spyc started there open to others is refused.
#[test]
fn a_file_started_anew_open_to_others_is_refused() {
    let (_tmp, dir, fd) = private_folder();
    let path = dir.join("mcp.log");
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let mode = Mode::RUSR | Mode::WUSR;
    let name = OsStr::new("mcp.log");
    let got = start_anew(&fd, name, &path, OFlags::APPEND, mode);
    assert!(got.is_err(), "a file open to others was used: {got:?}");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        start_anew(&fd, name, &path, OFlags::APPEND, mode).is_ok(),
        "premise: one closed to others is used"
    );
}

/// M55: a new file is put in place only where none is: another spyc's file
/// is never replaced.
#[test]
fn a_new_file_never_replaces_one_there() {
    let (_tmp, dir, _fd) = private_folder();
    let path = dir.join("token");
    assert!(write_new(&path, b"first").unwrap(), "premise: put in place");
    assert!(
        !write_new(&path, b"second").unwrap(),
        "said it put a file over one there"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"first",
        "the file there was replaced"
    );
}

/// A folder above the state root that only root or this user can change is
/// trusted on macOS, where a path is run by name; a sticky one too, as no
/// one else can move what is in it. A link, another user's folder, or one
/// others can write is not.
#[test]
fn a_folder_above_the_root_is_trusted_only_when_no_one_else_can_change_it() {
    use super::run::loose_folder;
    let me = 501;
    assert_eq!(loose_folder(true, me, 0o40_755, me), None, "this user's");
    assert_eq!(loose_folder(true, 0, 0o40_755, me), None, "root's");
    assert_eq!(
        loose_folder(true, 0, 0o41_777, me),
        None,
        "a sticky folder such as /tmp"
    );
    for (is_dir, owner, mode, what) in [
        (true, me, 0o40_775, "open to its group"),
        (true, me, 0o40_757, "open to others"),
        (true, 502, 0o40_755, "another user's"),
        (false, me, 0o120_755, "a link"),
    ] {
        assert!(
            loose_folder(is_dir, owner, mode, me).is_some(),
            "a folder {what} was trusted"
        );
    }
}

/// A member's staged copy with a second link is never read: the other name
/// may be a file of the user's elsewhere. One with a single link is read,
/// whatever the archive's mode on it.
#[test]
fn a_staged_copy_with_a_second_link_is_never_read() {
    let (_tmp, dir, _fd) = private_folder();
    let member = dir.join("notes.txt");
    std::fs::write(&member, b"the member").unwrap();
    std::fs::set_permissions(&member, std::fs::Permissions::from_mode(0o666)).unwrap();
    assert!(
        open_member(&member).is_ok(),
        "premise: a member with one link is read"
    );
    std::fs::hard_link(&member, dir.join("elsewhere")).unwrap();
    assert!(
        open_member(&member).is_err(),
        "a staged copy with a second link was read"
    );
}
