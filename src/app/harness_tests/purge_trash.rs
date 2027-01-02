//! Where a purge from the graveyard puts a file on Linux: in the user's home trash,
//! whatever disk the temporary directory is on, and nowhere when a restart would
//! lose it (#2628).
//!
//! The environment says where the home trash is, so each purge runs in a copy of the test
//! binary with one of its own. `/dev/shm` stands in for a `/tmp` in memory, and
//! `/var/tmp` for the disk of a home directory.

use super::*;
use crate::fork_lock::Fork as _;
use crate::state::graveyard::Graveyard;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Set in the copy: the directory with what it is to purge.
const COPY: &str = "SPYC_PURGE_COPY";
/// Set in the copy: spyc's own state.
const STATE: &str = "SPYC_PURGE_STATE";
/// Set in the copy: the keys that purge it.
const KEYS: &str = "SPYC_PURGE_KEYS";
/// Set in the copy: how many syncs of its purges go well before one doesn't.
const FAILS: &str = "SPYC_PURGE_FAILS";
const SAID: &str = "spyc said: ";

struct Disks {
    disk: TempDir,
    memory: TempDir,
    /// Where the graveyard is, on the disk unless a test moves it.
    state: PathBuf,
}

fn disks() -> Disks {
    let made_in = |at: &str| {
        let mut made = tempfile::Builder::new();
        made.prefix("spyc-purge-").tempdir_in(at).unwrap()
    };
    let disk = made_in("/var/tmp");
    let disks = Disks {
        state: disk.path().join("state"),
        disk,
        memory: made_in("/dev/shm"),
    };
    assert!(!is_tmpfs(disks.disk.path()), "premise: /var/tmp is a disk");
    assert!(is_tmpfs(disks.memory.path()), "premise: /dev/shm isn't one");
    disks
}

fn is_tmpfs(at: &Path) -> bool {
    let out = std::process::Command::new("stat")
        .args(["-f", "-c", "%T"])
        .arg(at)
        .fork_output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim() == "tmpfs"
}

impl Disks {
    fn home(&self) -> PathBuf {
        self.disk.path().join("home")
    }

    fn home_trash(&self) -> PathBuf {
        self.home().join(".local/share/Trash")
    }

    /// The one removed file's name, which nothing else on this machine has.
    fn name(&self) -> String {
        let own = self.disk.path().file_name().unwrap();
        format!("{}.txt", own.to_str().unwrap())
    }

    /// Remove a file and purge it by `keys`, with `vars` over a home on the disk
    /// and a temporary directory in memory. What spyc said.
    fn purge(&self, keys: &str, vars: &[(&str, Option<&Path>)]) -> String {
        std::fs::create_dir_all(self.home()).unwrap();
        std::fs::write(self.disk.path().join(self.name()), "keep me\n").unwrap();
        self.purge_what_is_there(keys, vars)
    }

    fn purge_what_is_there(&self, keys: &str, vars: &[(&str, Option<&Path>)]) -> String {
        let me = "app::harness_tests::purge_trash::a_copy_that_purges";
        let mut copy = std::process::Command::new(std::env::current_exe().unwrap());
        copy.args(["--exact", me, "--nocapture", "--test-threads=1"])
            .env(COPY, self.disk.path())
            .env(STATE, &self.state)
            .env(KEYS, keys)
            .env("HOME", self.home())
            .env("TMPDIR", self.memory.path())
            .env_remove("XDG_DATA_HOME");
        for (var, value) in vars {
            match value {
                Some(value) => copy.env(var, value),
                None => copy.env_remove(var),
            };
        }
        let out = copy.fork_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "the copy failed: {text}{err}");
        let said = text.lines().find_map(|line| line.split_once(SAID));
        said.unwrap_or_else(|| panic!("no purge: {text}")).1.into()
    }

    fn in_graveyard(&self) -> usize {
        crate::state::with_state_root(&self.state, || Graveyard::load().entries.len())
    }

    /// The file is in the trash `trash`, and nothing is left where it was unpacked.
    fn is_in(&self, trash: &Path, said: &str) {
        let file = trash.join("files").join(self.name());
        let there = std::fs::read_to_string(&file);
        assert_eq!(there.ok().as_deref(), Some("keep me\n"), "{said}");
        let info = format!("info/{}.trashinfo", self.name());
        assert!(trash.join(info).exists(), "a desktop doesn't list it");
        assert_eq!(self.in_graveyard(), 0, "{said}");
        self.left_nothing(trash.parent().unwrap());
    }

    /// The file is where it was, in the graveyard and in no trash.
    fn stays(&self, said: &str) {
        assert_eq!(self.in_graveyard(), 1, "{said}");
        for trash in [
            self.home_trash(),
            self.memory.path().join("Trash"),
            memory_trash(),
        ] {
            let file = trash.join("files").join(self.name());
            assert!(!file.exists(), "{}: {said}", file.display());
        }
    }

    fn left_nothing(&self, beside_trash: &Path) {
        for dir in [beside_trash, &self.home(), self.memory.path()] {
            let left: Vec<String> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.contains("spyc-copy") || name.contains("spyc-trash"))
                .collect();
            assert!(left.is_empty(), "{}: {left:?}", dir.display());
        }
    }
}

/// Take what a purge put in the shared trash of `/dev/shm` out of it.
impl Drop for Disks {
    fn drop(&mut self) {
        let name = self.name();
        let _ = std::fs::remove_file(memory_trash().join("files").join(&name));
        let info = format!("info/{name}.trashinfo");
        let _ = std::fs::remove_file(memory_trash().join(info));
    }
}

/// The trash of the disk `/dev/shm`, by the freedesktop rules.
fn memory_trash() -> PathBuf {
    let uid = rustix::process::getuid().as_raw();
    PathBuf::from(format!("/dev/shm/.Trash-{uid}"))
}

/// What the copy runs: it removes all that is in its directory but `home` and
/// `state`, then purges it by the keys it was given.
#[test]
fn a_copy_that_purges() {
    let Some(dir) = std::env::var_os(COPY).map(PathBuf::from) else {
        return;
    };
    let keys = std::env::var(KEYS).unwrap();
    let state = PathBuf::from(std::env::var_os(STATE).unwrap());
    crate::state::with_state_root(&state, || {
        for entry in std::fs::read_dir(&dir).unwrap().map(Result::unwrap) {
            let name = entry.file_name();
            if name != "home" && name != "state" {
                Graveyard::write_entry(&entry.path()).unwrap();
            }
        }
        if let Ok(n) = std::env::var(FAILS) {
            crate::fs::atomic::fail_a_sync_after(Some(n.parse().unwrap()));
        }
        if keys == "start" {
            // What spyc's start does with a graveyard that is too big.
            let mut app = App::test_app(dir.join("home"));
            let op = crate::app::graveyard_ops::GraveyardOp::CascadeToCap { cap: 0 };
            app.file_graveyard_outcome(crate::app::graveyard_ops::run_graveyard_op(op));
            app.apply_graveyard_outcomes();
            println!("{SAID}{}", app.flash_text().unwrap_or("nothing"));
            return;
        }
        let mut app = App::test_app(dir.join("home"));
        app.toggle_graveyard_view();
        for c in keys.chars() {
            for effect in app.handle_key(key(c)).unwrap() {
                if let Effect::Graveyard(op) = effect {
                    app.file_graveyard_outcome(crate::app::graveyard_ops::run_graveyard_op(op));
                }
            }
        }
        app.apply_graveyard_outcomes();
        println!("{SAID}{}", app.flash_text().unwrap_or("nothing"));
    });
}

/// Each way to purge.
const WAYS: [&str; 4] = ["x", "dd", "Zy", "start"];

#[test]
fn a_purge_goes_to_the_home_trash_with_the_temporary_directory_on_another_disk() {
    for keys in WAYS {
        let disks = disks();
        let said = disks.purge(keys, &[]);
        disks.is_in(&disks.home_trash(), &said);
        assert!(!said.contains("couldn't"), "{keys}: {said}");
    }
}

#[test]
fn a_purge_goes_where_the_users_trash_is_set_to_be() {
    let disks = disks();
    let data = disks.disk.path().join("home/data");
    let said = disks.purge("x", &[("XDG_DATA_HOME", Some(&data))]);
    disks.is_in(&data.join("Trash"), &said);
}

/// A folder with a link in it, and a link that leads nowhere, go whole.
#[test]
fn a_purged_folder_and_a_link_arrive_whole() {
    let disks = disks();
    std::fs::create_dir_all(disks.home()).unwrap();
    let folder = disks.disk.path().join("folder");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("sub/b.txt"), "beta\n").unwrap();
    std::os::unix::fs::symlink("sub/b.txt", folder.join("link")).unwrap();
    std::os::unix::fs::symlink("nowhere", disks.disk.path().join("dangling")).unwrap();
    let said = disks.purge_what_is_there("Zy", &[]);
    assert_eq!(disks.in_graveyard(), 0, "{said}");
    let files = disks.home_trash().join("files");
    let link = std::fs::read_to_string(files.join("folder/link"));
    assert_eq!(link.unwrap(), "beta\n");
    let dangling = std::fs::read_link(files.join("dangling")).unwrap();
    assert_eq!(dangling, Path::new("nowhere"));
    disks.left_nothing(&disks.home().join(".local/share"));
}

/// With `.trashinfo` after it, the name would be longer than a disk takes.
#[test]
fn a_purged_file_with_the_longest_name_goes_to_the_trash() {
    let disks = disks();
    std::fs::create_dir_all(disks.home()).unwrap();
    let name = "n".repeat(255);
    std::fs::write(disks.disk.path().join(&name), "keep me\n").unwrap();
    let said = disks.purge_what_is_there("x", &[]);
    assert_eq!(disks.in_graveyard(), 0, "{said}");
    let (trash, cut) = (disks.home_trash(), "n".repeat(245));
    let there = std::fs::read_to_string(trash.join("files").join(&cut));
    assert_eq!(there.unwrap(), "keep me\n");
    let info = std::fs::read_to_string(trash.join(format!("info/{cut}.trashinfo")));
    assert!(info.unwrap().contains(&name), "its own name is lost");
}

/// With the user's trash in memory a restart would lose what is in it: the file
/// stays in the graveyard, and spyc says why.
#[test]
fn a_purge_to_a_trash_in_memory_keeps_the_file() {
    for keys in WAYS {
        let disks = disks();
        let data = disks.memory.path();
        let said = disks.purge(keys, &[("XDG_DATA_HOME", Some(data))]);
        disks.stays(&said);
        assert!(said.contains("couldn't"), "{keys}: {said}");
        if keys != "start" {
            assert!(said.contains("in memory"), "{keys}: {said}");
        }
        disks.left_nothing(data);
    }
}

/// On a live system the graveyard is in memory as well, on the same disk: the file is
/// lost with it in either place, so it is purged as anywhere else.
#[test]
fn a_purge_from_a_graveyard_in_memory_goes_to_a_trash_in_memory() {
    for keys in WAYS {
        let mut disks = disks();
        disks.state = disks.memory.path().join("state");
        let home = disks.memory.path().join("home");
        let said = disks.purge(keys, &[("HOME", Some(&home))]);
        disks.is_in(&home.join(".local/share/Trash"), &said);
        assert!(!said.contains("couldn't"), "{keys}: {said}");
    }
}

/// A graveyard in memory and a trash on the disk: the file goes where it outlasts a
/// restart.
#[test]
fn a_purge_from_a_graveyard_in_memory_goes_to_the_trash_on_the_disk() {
    let mut disks = disks();
    disks.state = disks.memory.path().join("state");
    let said = disks.purge("x", &[]);
    disks.is_in(&disks.home_trash(), &said);
}

/// The graveyard's path is in memory, and a link in it leads to the disk.
#[test]
fn a_purge_from_a_graveyard_that_leads_to_the_disk_keeps_the_file() {
    let mut disks = disks();
    let link = disks.memory.path().join("link");
    std::fs::create_dir_all(disks.home()).unwrap();
    std::os::unix::fs::symlink(disks.home(), &link).unwrap();
    disks.state = link.join("state");
    let data = disks.memory.path().to_path_buf();
    let said = disks.purge("x", &[("XDG_DATA_HOME", Some(&data))]);
    disks.stays(&said);
    assert!(said.contains("in memory"), "{said}");
}

/// The trash is a link from a home on the disk to a folder in memory.
#[test]
fn a_purge_to_a_trash_that_leads_into_memory_keeps_the_file() {
    let disks = disks();
    let trash = disks.home_trash();
    std::fs::create_dir_all(trash.parent().unwrap()).unwrap();
    let leads_to = disks.memory.path().join("Trash");
    std::fs::create_dir(&leads_to).unwrap();
    std::os::unix::fs::symlink(&leads_to, &trash).unwrap();
    let said = disks.purge("x", &[]);
    disks.stays(&said);
    assert!(said.contains("in memory"), "{said}");
}

#[test]
fn a_purge_with_no_home_for_a_trash_keeps_the_file() {
    let disks = disks();
    let said = disks.purge("x", &[("HOME", None)]);
    disks.stays(&said);
    assert!(said.contains("HOME"), "{said}");
}

/// A trash that can't be made, a file being where it goes.
#[test]
fn a_purge_the_trash_refuses_keeps_the_file_and_leaves_nothing() {
    let disks = disks();
    let data = disks.home().join(".local/share");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("Trash"), "").unwrap();
    let said = disks.purge("Zy", &[]);
    assert_eq!(disks.in_graveyard(), 1, "{said}");
    assert!(said.contains("trash: "), "it doesn't say why: {said}");
    disks.left_nothing(&data);
}

/// What a spyc killed in the middle of a purge left beside the trash.
#[test]
fn a_purge_takes_away_what_a_killed_one_left() {
    let disks = disks();
    let data = disks.home().join(".local/share");
    let left = left_by_a_killed_one(&data);
    let said = disks.purge("x", &[]);
    assert!(!left.exists(), "{said}");
    disks.is_in(&disks.home_trash(), &said);
}

/// The folder that a spyc killed in the middle of a purge left in `within`.
fn left_by_a_killed_one(within: &Path) -> PathBuf {
    let left = within.join(".spyc-copy-a1B2c3");
    std::fs::create_dir_all(left.join("tree")).unwrap();
    std::fs::write(left.join("tree/half.txt"), "ha").unwrap();
    let machine = rustix::system::uname();
    let mark = format!("spyc on {}\n", machine.nodename().to_str().unwrap());
    std::fs::write(left.join("spyc-copies-here"), mark).unwrap();
    left
}

/// A user's first purge, with no trash and no `~/.local`, unpacks in the home. The next one
/// finds a trash (#2749).
#[test]
fn a_purge_takes_away_what_a_killed_first_one_left_in_the_home() {
    for keys in WAYS {
        let disks = disks();
        std::fs::create_dir_all(disks.home_trash()).unwrap();
        let left = [disks.home(), disks.home().join(".local")].map(|at| left_by_a_killed_one(&at));
        let said = disks.purge(keys, &[]);
        assert!(!left.iter().any(|at| at.exists()), "{keys}: {said}");
        disks.is_in(&disks.home_trash(), &said);
    }
}

/// The graveyard's copy goes only once the trash's is on its disk (#2749).
#[test]
fn a_purge_whose_flush_fails_keeps_the_entry_and_says_so() {
    for keys in WAYS {
        let mut failures = 0;
        for n in 0.. {
            let disks = disks();
            let n = PathBuf::from(n.to_string());
            let said = disks.purge(keys, &[(FAILS, Some(&n))]);
            if !said.contains("couldn't") {
                disks.is_in(&disks.home_trash(), &said);
                break;
            }
            failures += 1;
            assert_eq!(disks.in_graveyard(), 1, "{keys}, {n:?}: {said}");
            // The trim at the start says only how many.
            let says_why = keys == "start" || said.contains("may not be on the disk yet");
            assert!(says_why, "{keys}, {n:?}: {said}");
        }
        assert!(failures > 0, "{keys}: nothing was flushed");
    }
}
