//! The state helper's own steps, each by itself: the move-aside, its one
//! line on stderr, the file started after it, and a new file put in place
//! only where none is (refuter round 3's surviving mutants M52 to M55), and
//! the checks before a member is read or named for another program (round
//! 4's X1, X3 and X8).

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

/// A state root of the test's own, checked and held as spyc's start holds
/// one, with a member staged in it.
#[cfg(target_os = "linux")]
fn held_root_with_member() -> (tempfile::TempDir, PathBuf, PathBuf) {
    use std::os::unix::fs::DirBuilderExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let member = root.join("archives/1-abc/notes.txt");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(member.parent().unwrap())
        .unwrap();
    std::fs::write(&member, b"the member").unwrap();
    settle_root_at(&root).unwrap();
    (tmp, root, member)
}

/// X1: a member named for another program is one that program reads, as
/// the pager, `$PAGER` and an editor are: on Linux the path goes through
/// this spyc's pid in `/proc`, where `self` would name the reader's own
/// descriptors.
#[cfg(target_os = "linux")]
#[test]
fn a_member_named_for_another_program_is_read_by_it() {
    use crate::fork_lock::Fork as _;
    let (_tmp, root, member) = held_root_with_member();
    let named = crate::state::with_state_root(&root, || member_path(&member)).unwrap();
    assert_ne!(named, member, "premise: named through the held root");
    let out = std::process::Command::new("cat")
        .arg(&named)
        .fork_output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "the member",
        "another program couldn't read the member at {}: {}",
        named.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// X3: a file is named for another program, a jar or the pager, only once
/// its check passed: a link in a member's or a store entry's place is
/// refused, never named.
#[cfg(target_os = "linux")]
#[test]
fn a_file_that_fails_its_check_is_never_named_for_another_program() {
    let (_tmp, root, member) = held_root_with_member();
    let link = member.with_file_name("link.txt");
    std::os::unix::fs::symlink(&member, &link).unwrap();
    crate::state::with_state_root(&root, || {
        assert!(
            member_path(&member).is_ok(),
            "premise: the member itself is named"
        );
        let named = member_path(&link);
        assert!(named.is_err(), "a link was named as a member: {named:?}");
        let named = jar_path(&link);
        assert!(named.is_err(), "a link was named as a jar: {named:?}");
    });
}

/// X8: a member's staged copy is read only when the file opened is a plain
/// file of this user's: a FIFO there is refused without waiting on it, and
/// a file of another user's is refused.
#[test]
fn a_staged_copy_that_isnt_a_plain_file_of_the_users_is_never_read() {
    use crate::fork_lock::Fork as _;
    let (_tmp, dir, _fd) = private_folder();
    let member = dir.join("notes.txt");
    std::fs::write(&member, b"the member").unwrap();
    assert!(
        open_member(&member).is_ok(),
        "premise: the user's own member is read"
    );
    let theirs = as_uid(this_uid() + 1, || open_member(&member));
    assert!(theirs.is_err(), "another user's file was read: {theirs:?}");
    let fifo = dir.join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .fork_status()
            .unwrap()
            .success()
    );
    let read = open_member(&fifo);
    assert!(read.is_err(), "a FIFO was opened as a member: {read:?}");
}

/// X7: a temporary directory spyc makes is the user's alone, `0700`
/// whatever the umask.
#[test]
fn a_temporary_directory_is_the_users_alone() {
    let dir = temp_dir("spyc-test-").unwrap();
    let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "a temporary directory others can reach");
}

/// #1848's claim: a link onto a name already there is refused and leaves
/// that file as it was; one to a new name is made, and its second name is
/// told and read.
#[test]
fn a_link_onto_a_name_there_is_refused() {
    let (_tmp, dir, _fd) = private_folder();
    let mine = dir.join(".claim.mine");
    write(&mine, b"mine").unwrap();
    let theirs = dir.join("claim");
    write(&theirs, b"theirs").unwrap();
    let (answer, links) = link_new(&mine, &theirs).unwrap();
    assert_eq!(
        answer.map_err(|e| e.kind()),
        Err(io::ErrorKind::AlreadyExists),
        "a link was made over a name there"
    );
    assert_eq!(links, Some(1), "the refused link counted as a name");
    assert_eq!(
        std::fs::read(&theirs).unwrap(),
        b"theirs",
        "the file there was replaced"
    );
    let next = dir.join("claim.1");
    let (answer, links) = link_new(&mine, &next).unwrap();
    assert!(answer.is_ok(), "premise: a link to a new name: {answer:?}");
    assert_eq!(links, Some(2), "the link made wasn't told");
    assert_eq!(
        read_linked(&next).unwrap(),
        b"mine",
        "a claim with two names"
    );
}

/// #1848's claim: a folder that is a link is refused, and nothing is linked
/// where it leads; so is a claimant's file that is a link.
#[test]
fn a_link_through_a_linked_folder_is_refused() {
    let (_tmp, dir, _fd) = private_folder();
    let mine = dir.join(".claim.mine");
    write(&mine, b"mine").unwrap();
    let real = dir.join("real");
    make_dir(&real).unwrap();
    let claims = dir.join("claims");
    std::os::unix::fs::symlink(&real, &claims).unwrap();
    let got = link_new(&mine, &claims.join("claim"));
    assert!(
        got.is_err(),
        "a claim was linked in a linked folder: {got:?}"
    );
    assert!(
        real.join("claim").symlink_metadata().is_err(),
        "a claim was made where the link leads"
    );
    let link = dir.join(".claim.link");
    std::os::unix::fs::symlink(&mine, &link).unwrap();
    assert!(
        link_new(&link, &dir.join("claim")).is_err(),
        "a claimant's file that is a link was linked"
    );
}

/// #2186: creates of one new file at once each open it, as two spycs
/// starting session jars at once each open the sessions' `starting.lock`.
/// macOS tells an `openat` with `O_CREAT` that meets another create of the
/// same new name `ENOENT`; Linux never does, so only macOS fails this
/// without the fix.
#[test]
fn creates_of_one_new_file_at_once_each_open_it() {
    use std::sync::{Arc, Barrier};
    const AT_ONCE: usize = 4;
    const ROUNDS: usize = 300;
    let (_tmp, dir, _fd) = private_folder();
    let barrier = Arc::new(Barrier::new(AT_ONCE));
    let mut creates = Vec::with_capacity(AT_ONCE);
    for _ in 0..AT_ONCE {
        let (barrier, dir) = (Arc::clone(&barrier), dir.clone());
        creates.push(std::thread::spawn(move || {
            (0..ROUNDS)
                .filter_map(|round| {
                    barrier.wait();
                    let path = dir.join(format!("starting-{round}.lock"));
                    open_file(&path, OFlags::empty())
                        .err()
                        .map(|e| format!("round {round}: {e}"))
                })
                .collect::<Vec<_>>()
        }));
    }
    let failed: Vec<String> = creates
        .into_iter()
        .flat_map(|create| create.join().unwrap())
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {} creates of a new file failed, the first: {:?}",
        failed.len(),
        AT_ONCE * ROUNDS,
        failed.iter().take(3).collect::<Vec<_>>()
    );
}

/// A stored copy of another user's is refused by its own check, in a folder
/// no state-root check refuses first, and is left as it is; this user's own
/// copy there, open to its group, is used and closed.
#[test]
fn a_stored_copy_of_another_users_is_refused_by_its_own_check() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("x.dat");
    std::fs::write(&path, "bytes").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o664)).unwrap();
    let other = rustix::process::getuid().as_raw() + 1;
    let err = as_uid(other, || open_stored(&path)).unwrap_err();
    assert!(err.to_string().contains("belongs to"), "{err}");
    let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(), 0o664, "a refused copy was changed");
    let (_, was) = open_stored(&path).expect("premise: this user's own copy is used");
    assert_eq!((was & 0o777, mode()), (0o664, 0o600));
}
