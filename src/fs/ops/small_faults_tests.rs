//! What a copy or a move says and does with what isn't a plain file, or can't be brought
//! (#2735).

use super::tests::names;
use super::*;
use crate::fork_lock::Fork as _;
use std::fs::File;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use tempfile::{TempDir, tempdir};

/// A folder `d` with the files `a`, `b` and `sub/c`, each holding its name, and a
/// folder `to`.
struct Two(TempDir);

impl Two {
    fn new() -> Self {
        let two = Self(tempdir().unwrap());
        fs::create_dir_all(two.from("sub")).unwrap();
        fs::create_dir(two.at("to")).unwrap();
        for name in ["a", "b", "sub/c"] {
            fs::write(two.from(name), name).unwrap();
        }
        two
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn from(&self, name: &str) -> PathBuf {
        self.at("d").join(name)
    }

    fn to(&self, name: &str) -> PathBuf {
        self.at("to/d").join(name)
    }

    fn copy(&self) -> io::Result<()> {
        copy_selection_to(&[&self.at("d")], &self.at("to"))
    }

    /// Move `d` into `to` as to another disk.
    fn move_far(&self) -> io::Result<()> {
        let from = self.at("d");
        let mut copies = Copies::of(&[&from], Apart::default(), "move");
        move_by_copying(&from, &self.at("to/d"), &mut copies)
    }

    fn assert_files_there(&self) {
        for name in ["a", "b", "sub/c"] {
            assert_eq!(fs::read_to_string(self.to(name)).unwrap(), name);
        }
    }
}

fn mkfifo(at: &Path) {
    let made = std::process::Command::new(crate::fork_lock::tool("mkfifo"))
        .arg(at)
        .fork_status();
    assert!(made.unwrap().success(), "mkfifo");
}

fn mode(at: &Path) -> u32 {
    fs::symlink_metadata(at).unwrap().mode() & 0o7777
}

fn set_mode(at: &Path, mode: u32) {
    fs::set_permissions(at, fs::Permissions::from_mode(mode)).unwrap();
}

/// A pipe is made anew, and nothing is taken out of the one there.
#[test]
fn a_folder_with_a_pipe_is_copied_whole_and_the_pipe_never_read() {
    use std::io::{Read as _, Write as _};
    let two = Two::new();
    let pipe = two.from("sub/pipe");
    mkfifo(&pipe);
    set_mode(&pipe, 0o620);
    // Open for both, it holds up no one who opens it.
    let mut open = File::options().read(true).write(true).open(&pipe).unwrap();
    open.write_all(b"in it").unwrap();
    two.copy().unwrap();
    let there = fs::symlink_metadata(two.to("sub/pipe")).unwrap();
    assert!(there.file_type().is_fifo());
    assert_eq!(mode(&two.to("sub/pipe")), 0o620);
    two.assert_files_there();
    let mut held = [0; 5];
    open.read_exact(&mut held).unwrap();
    assert_eq!(&held, b"in it");
    drop(open);
    // With no one at the other end, whoever opens one waits for ever.
    two.copy().unwrap();
    assert_eq!(names(&two.to("sub")), ["c", "pipe"]);
}

/// A pipe that meets a file leaves it.
#[test]
fn a_pipe_doesnt_replace_a_file() {
    let two = Two::new();
    let pipe = two.at("a");
    mkfifo(&pipe);
    let _open = File::options().read(true).write(true).open(&pipe).unwrap();
    fs::write(two.at("to/a"), "its own").unwrap();
    let why = copy_selection_to(&[&pipe], &two.at("to")).unwrap_err();
    assert!(why.to_string().contains("to/a"), "{why}");
    assert_eq!(fs::read_to_string(two.at("to/a")).unwrap(), "its own");
}

#[test]
fn a_socket_is_left_out_and_said_and_the_rest_is_copied() {
    let two = Two::new();
    let _socket = UnixListener::bind(two.from("sub/s")).unwrap();
    let why = two.copy().expect_err("it isn't whole").to_string();
    assert!(why.contains("sub/s") && why.contains("socket"), "{why}");
    two.assert_files_there();
    assert_eq!(names(&two.to("sub")), ["c"]);
}

/// What an earlier copy brought is there already: a link too.
#[test]
fn a_copy_made_again_goes_past_the_links_it_brought() {
    let two = Two::new();
    symlink("a", two.from("link")).unwrap();
    symlink("nowhere", two.from("sub/dangling")).unwrap();
    two.copy().unwrap();
    fs::write(two.from("a"), "newer").unwrap();
    two.copy().unwrap();
    assert_eq!(fs::read_link(two.to("link")).unwrap(), Path::new("a"));
    assert_eq!(fs::read_to_string(two.to("a")).unwrap(), "newer");
}

/// Both lead to one file, and neither is the other. A move onto what the link leads to
/// is still refused, or that file would go.
#[test]
fn a_link_picked_itself_is_copied_again() {
    let two = Two::new();
    let link = two.at("link");
    symlink(two.from("a"), &link).unwrap();
    for _ in 0..2 {
        copy_selection_to(&[&link], &two.at("to")).unwrap();
    }
    assert_eq!(fs::read_link(two.at("to/link")).unwrap(), two.from("a"));
    let onto_it = two.from("link");
    fs::rename(two.from("a"), &onto_it).unwrap();
    fs::remove_file(&link).unwrap();
    symlink(&onto_it, &link).unwrap();
    assert!(move_selection_to(&[&link], &two.at("d")).is_err());
    assert_eq!(fs::read_to_string(&onto_it).unwrap(), "a");
}

/// Another link or a file there isn't replaced, and which it is is said.
#[test]
fn a_link_that_meets_something_else_leaves_it_and_names_it() {
    for is_link in [true, false] {
        let two = Two::new();
        symlink("a", two.from("link")).unwrap();
        fs::create_dir(two.to("")).unwrap();
        if is_link {
            symlink("b", two.to("link")).unwrap();
        } else {
            fs::write(two.to("link"), "its own").unwrap();
        }
        let why = two.copy().unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::AlreadyExists);
        assert!(why.to_string().contains("to/d/link"), "{why}");
        if is_link {
            assert_eq!(fs::read_link(two.to("link")).unwrap(), Path::new("b"));
        } else {
            assert_eq!(fs::read_to_string(two.to("link")).unwrap(), "its own");
        }
    }
}

#[test]
fn a_copy_with_no_room_names_the_file_it_was_making() {
    let two = Two::new();
    halfway(|| Err(rustix::io::Errno::NOSPC.into()));
    let why = copy_selection_to(&[&two.from("b")], &two.at("to")).unwrap_err();
    assert_eq!(why.kind(), io::ErrorKind::StorageFull);
    assert!(why.to_string().contains("to/b"), "{why}");
    assert!(!why.to_string().contains(".spyc-copy"), "{why}");
}

/// Why comes first, and the folder once, as much of its end as there is room for: the line
/// has room for little more.
#[test]
fn a_folder_that_takes_no_file_is_named_once_and_after_the_cause() {
    for deeper in ["", &"d/".repeat(60)] {
        let two = Two::new();
        let to = two.at("to").join(deeper).join("last");
        fs::create_dir_all(&to).unwrap();
        set_mode(&to, 0o555);
        let copied = copy_selection_to(&[&two.from("b")], &to);
        set_mode(&to, 0o755);
        let why = copied.unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::PermissionDenied);
        let said = why.to_string();
        let cause = "Permission denied (os error 13): no file can be made in '";
        assert!(said.starts_with(cause), "{said}");
        assert!(said.ends_with("/last'"), "{said}");
        assert_eq!(said.matches("last").count(), 1, "{said}");
        assert!(!said.contains(".spyc-copy"), "{said}");
        assert!(said.chars().count() <= cause.len() + 81, "{said}");
    }
}

/// What Linux says of a file with another mounted on it, as a container's `/etc/hosts` is.
#[test]
fn a_file_with_another_mounted_on_it_is_named_with_what_may_keep_it() {
    let why = failed_at(rustix::io::Errno::BUSY.into(), Path::new("/etc/hosts"));
    assert_eq!(why.kind(), io::ErrorKind::ResourceBusy);
    let said = why.to_string();
    assert!(said.contains("'/etc/hosts'"), "{said}");
    assert!(said.contains("mounted"), "{said}");
}

/// A file, or a folder.
#[test]
fn a_copy_of_what_cant_be_read_names_it() {
    for name in ["sub/c", "sub"] {
        let two = Two::new();
        let closed = two.from(name);
        set_mode(&closed, 0);
        let copied = two.copy();
        set_mode(&closed, 0o755);
        let why = copied.unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::PermissionDenied);
        let named = closed.display().to_string();
        assert!(why.to_string().contains(&named), "{why}");
    }
}

/// It is the folder that takes no name, or the one that lets none go.
#[test]
fn a_move_that_is_refused_names_where() {
    for (shut, named) in [("to", "to/a"), ("d", "d/a")] {
        let two = Two::new();
        set_mode(&two.at(shut), 0o555);
        let moved = move_selection_to(&[&two.from("a")], &two.at("to"));
        set_mode(&two.at(shut), 0o755);
        let why = moved.unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::PermissionDenied);
        assert!(why.to_string().contains(named), "{why}");
        assert!(two.from("a").exists());
    }
}

/// Modes, times and extended attributes, a folder's and a link's too. A folder that is
/// closed to writing takes its files first.
#[test]
fn a_move_to_another_disk_keeps_what_a_rename_would() {
    use rustix::fs::{AtFlags, CWD, Timespec, Timestamps, XattrFlags};
    use rustix::fs::{getxattr, setxattr, utimensat};
    const NAME: &str = "user.spyc-test";
    let two = Two::new();
    symlink("a", two.from("link")).unwrap();
    let given = |at: &Path| setxattr(at, NAME, b"held", XattrFlags::empty()).is_ok();
    // Not every disk has them.
    let attributes = ["a", "sub"].map(|name| given(&two.from(name))) == [true; 2];
    for (name, mode) in [("a", 0o440), ("sub/c", 0o604), ("sub", 0o710), ("", 0o750)] {
        set_mode(&two.from(name), mode);
    }
    let then = Timespec {
        tv_sec: 1_000_000_000,
        tv_nsec: 0,
    };
    let times = Timestamps {
        last_access: then,
        last_modification: then,
    };
    let all = ["a", "b", "sub/c", "link", "sub", ""];
    for name in all {
        utimensat(CWD, two.from(name), &times, AtFlags::SYMLINK_NOFOLLOW).unwrap();
    }
    let has = |at: PathBuf| {
        let there = fs::symlink_metadata(&at).unwrap();
        (there.mode(), there.mtime())
    };
    let was = all.map(|name| has(two.from(name)));
    two.move_far().unwrap();
    assert_eq!(all.map(|name| has(two.to(name))), was);
    for name in ["a", "sub"] {
        let mut value = [0_u8; 4];
        let got = getxattr(two.to(name), NAME, &mut value[..]);
        assert!(
            !attributes || got == Ok(4) && &value == b"held",
            "{name}: {got:?}"
        );
    }
}

/// Its first place can't be emptied, so what it holds stays there too, and is named.
/// With that one opened the move can be made again: the new one takes files until then.
#[test]
fn a_folder_closed_to_writing_can_be_moved_again_once_it_is_opened() {
    let two = Two::new();
    set_mode(&two.from("sub"), 0o555);
    let moved = two.move_far();
    set_mode(&two.from("sub"), 0o755);
    two.assert_files_there();
    let why = moved.unwrap_err().to_string();
    assert!(why.contains("d/sub/c"), "{why}");
    assert_eq!(fs::read_to_string(two.from("sub/c")).unwrap(), "sub/c");
    let again = two.move_far();
    set_mode(&two.to("sub"), 0o755);
    again.unwrap();
    two.assert_files_there();
    assert!(!two.from("").exists());
}

#[test]
fn an_empty_folder_closed_to_writing_arrives_closed() {
    let two = Two::new();
    fs::create_dir(two.from("shut")).unwrap();
    set_mode(&two.from("shut"), 0o555);
    two.move_far().unwrap();
    assert_eq!(mode(&two.to("shut")), 0o555);
    assert!(!two.from("").exists());
}

/// The second move finds the folders there, and those keep the mode they have.
#[test]
fn a_move_that_fails_leaves_its_folders_as_they_were() {
    let two = Two::new();
    for name in ["a", "b"] {
        fs::remove_file(two.from(name)).unwrap();
    }
    // The usual umask takes the group's write from a new one.
    let all = ["sub", ""];
    for name in all {
        set_mode(&two.from(name), 0o770);
    }
    halfway(|| Err(rustix::io::Errno::NOSPC.into()));
    two.move_far().unwrap_err();
    assert_eq!(all.map(|name| mode(&two.to(name))), [0o770; 2]);
    two.move_far().unwrap();
    assert_eq!(all.map(|name| mode(&two.to(name))), [0o770; 2]);
    assert_eq!(fs::read_to_string(two.to("sub/c")).unwrap(), "sub/c");
}

/// Its mode says what its group may do, so it is of the same one.
#[test]
fn a_file_moved_to_another_disk_keeps_its_group() {
    let two = Two::new();
    let there = fs::metadata(two.at("to")).unwrap().gid();
    let own = rustix::process::getegid().as_raw();
    let groups = rustix::process::getgroups().unwrap();
    let mut groups = groups.into_iter().map(rustix::process::Gid::as_raw);
    // A user in one group alone has none to tell it by.
    let Some(other) = groups.find(|group| ![there, own].contains(group)) else {
        return;
    };
    for name in ["a", "sub"] {
        std::os::unix::fs::chown(two.from(name), None, Some(other)).unwrap();
    }
    set_mode(&two.from("a"), 0o640);
    two.move_far().unwrap();
    for name in ["a", "sub"] {
        assert_eq!(fs::metadata(two.to(name)).unwrap().gid(), other, "{name}");
    }
    assert_eq!(mode(&two.to("a")), 0o640);
}

/// Finder's Locked, on the one that is there.
#[cfg(target_os = "macos")]
#[test]
fn a_move_onto_a_locked_file_names_that_one() {
    let two = Two::new();
    let there = two.at("to/a");
    fs::write(&there, "its own").unwrap();
    let chflags = |flag: &str| {
        let done = std::process::Command::new(crate::fork_lock::tool("chflags"))
            .arg(flag)
            .arg(&there)
            .fork_status();
        assert!(done.unwrap().success(), "chflags {flag}");
    };
    chflags("uchg");
    let moved = move_selection_to(&[&two.from("a")], &two.at("to"));
    chflags("nouchg");
    let why = moved.unwrap_err().to_string();
    assert!(why.contains("to/a"), "{why}");
    assert_eq!(fs::read_to_string(&there).unwrap(), "its own");
}

#[test]
fn a_folder_that_was_there_keeps_its_mode() {
    let two = Two::new();
    fs::create_dir(two.to("")).unwrap();
    set_mode(&two.to(""), 0o711);
    set_mode(&two.from(""), 0o750);
    two.move_far().unwrap();
    assert_eq!(mode(&two.to("")), 0o711);
    assert_eq!(names(&two.to("")), ["a", "b", "sub"]);
}

/// A socket has no place on another disk, and nothing of its folder goes without it.
#[test]
fn a_move_that_leaves_something_out_keeps_the_source() {
    let two = Two::new();
    let _socket = UnixListener::bind(two.from("sub/s")).unwrap();
    let pipe = two.from("pipe");
    mkfifo(&pipe);
    let open = File::options().read(true).write(true).open(&pipe).unwrap();
    let why = two.move_far().unwrap_err().to_string();
    assert!(why.contains("sub/s"), "{why}");
    assert_eq!(names(&two.from("")), ["a", "b", "pipe", "sub"]);
    drop(open);
    fs::remove_file(two.from("sub/s")).unwrap();
    two.move_far().unwrap();
    assert!(!two.from("").exists());
    assert_eq!(names(&two.to("")), ["a", "b", "pipe", "sub"]);
}

type Brings = fn(&[&Path], &Path) -> io::Result<()>;

#[test]
fn one_file_onto_one_that_is_there_is_refused_in_words_of_one_file() {
    let both: [(&str, Brings); 2] = [("copy", copy_selection_to), ("move", move_selection_to)];
    for (verb, bring) in both {
        let two = Two::new();
        let (a, b) = (two.from("a"), two.from("b"));
        let why = bring(&[&a], &b).unwrap_err().to_string();
        assert!(why.starts_with(&format!("cannot {verb} ")), "{why}");
        assert!(why.contains("is there already"), "{why}");
        assert!(!why.contains("multiple"), "{why}");
        let held = [&a, &b].map(|at| fs::read_to_string(at).unwrap());
        assert_eq!(held, ["a", "b"], "{verb}");

        let why = bring(&[&a, &b], &two.from("sub/c")).unwrap_err();
        let why = why.to_string();
        assert!(why.contains("isn't a folder"), "{verb}: {why}");
        assert!(!why.contains("moving"), "{verb}: {why}");
    }
}

/// On one disk, where the system refuses the rename: whose name is taken is said, and not
/// the system's number for it.
#[test]
fn a_move_onto_a_folder_with_something_in_it_says_which() {
    let tmp = tempdir().unwrap();
    let [from, to] = ["d", "to"].map(|name| tmp.path().join(name));
    for (at, name) in [(&from, "a"), (&to.join("d"), "b")] {
        fs::create_dir_all(at).unwrap();
        fs::write(at.join(name), name).unwrap();
    }
    let why = move_selection_to(&[&from], &to).unwrap_err().to_string();
    assert!(why.starts_with("cannot move 'd': '"), "{why}");
    assert!(why.ends_with("to/d' is there already, not empty"), "{why}");
}

/// Both names are in it, however deep the folders are, with room for `error: `.
#[test]
fn the_message_about_two_that_are_one_fits_the_line() {
    let tmp = tempdir().unwrap();
    let deep = tmp.path().join("a-folder-with-a-long-name/".repeat(4));
    let [one, two, to] = ["one", "two", "to"].map(|at| deep.join(at));
    for folder in [&one, &two, &to] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("a.txt"), folder.to_str().unwrap()).unwrap();
    }
    let picked = [one.join("a.txt"), two.join("a.txt")];
    let why = copy_selection_to(&[&picked[0], &picked[1]], &to).unwrap_err();
    let why = why.to_string();
    assert!(why.len() <= 150, "{}: {why}", why.len());
    assert!(
        why.contains("one/a.txt") && why.contains("two/a.txt"),
        "{why}"
    );
}
