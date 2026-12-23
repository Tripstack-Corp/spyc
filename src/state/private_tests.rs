//! The state directory is this user's alone, whatever the umask (the owner's
//! ruling of 2026-12-14): what spyc makes there is `0700` and `0600`, it
//! trusts a directory there by the jars' one check, a state directory that
//! isn't this user's stops spyc, and nothing in it that isn't this user's, or
//! is a link, is read or written through.
//!
//! Another user is stood in for by [`super::private::as_uid`]: run as another
//! uid, spyc sees what this user made as that user's, which a test can't make
//! without root.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::fork_lock::Fork;
use crate::state::private::{as_uid, settle_root_at};
use crate::state::sessions::{Manifest, load_manifests_in, save_session, save_session_durably};

/// A uid that isn't this user's.
fn another_user() -> u32 {
    rustix::process::getuid().as_raw() + 1
}

fn mode(path: &Path) -> u32 {
    path.symlink_metadata()
        .expect("its mode")
        .permissions()
        .mode()
        & 0o7777
}

/// Each directory and file under `root`, `root` first, with its kind and
/// mode; a link is listed, never followed.
fn listing(root: &Path) -> Vec<(PathBuf, &'static str, u32)> {
    let meta = root.symlink_metadata().expect("a listed path");
    let kind = if meta.is_dir() {
        "dir"
    } else if meta.is_file() {
        "file"
    } else if meta.file_type().is_symlink() {
        "link"
    } else {
        "other"
    };
    let mut out = vec![(root.to_path_buf(), kind, mode(root))];
    if kind == "dir" {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(root)
            .expect("a listed directory")
            .map(|e| e.expect("an entry").path())
            .collect();
        entries.sort();
        for entry in entries {
            out.extend(listing(&entry));
        }
    }
    out
}

fn context(root: &Path) -> crate::context::SpycContext {
    crate::context::SpycContext {
        root: root.to_path_buf(),
        cwd: root.to_path_buf(),
        cursor_file: None,
        picks: Vec::new(),
        inventory: Vec::new(),
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: None,
        session_name: "S".to_string(),
        pid: std::process::id(),
        version: String::new(),
        archive_mounts: Vec::new(),
    }
}

fn session(id: u64) -> Manifest {
    Manifest::one_project(
        id,
        1_700_000_000 + id,
        &format!("S{id}"),
        "/tmp/proj",
        Vec::new(),
    )
}

/// What spyc writes in its state directory as it starts, opens a tab, runs a
/// capture, detaches, saves and closes a project, each through the function
/// spyc writes it with.
fn write_a_sessions_state(root: &Path) {
    crate::state::with_state_root(root, || {
        // Start: the context file, the MCP log and the event log.
        let ctx = crate::context::process_context_path(root, crate::project_id::ProjectId::new());
        crate::context::write_context_file(&ctx, &context(root)).expect("the context file");
        drop(crate::state::open_state_file_append("mcp.log").expect("the MCP log"));
        let events = root.join("events");
        crate::state::event_log::append(&events, &events.join("S.log"), &["started".to_string()])
            .expect("the event log");
        // A tab, a capture: what was typed at `^a c` and `!`.
        crate::state::History::load_file("pane_history").push("sh");
        crate::state::History::load_file("history").push("ls");
        // `^d`: the session's name, kept by its socket's address.
        crate::pane::jar::session::write_name(Path::new("/nowhere/0123abcd.sock"), "S")
            .expect("the session's name");
        // A save, and the save as a project closes.
        save_session(&session(1)).expect("a save");
        save_session_durably(&session(2)).expect("a durable save");
        // A project's startup tabs, approved.
        crate::state::tab_consent::set_consent(Path::new("/repo/.spycrc.toml"), &[], true);
    });
}

/// Set in the copy of the test binary [`private_at_umask`] runs, to the
/// umask it runs at.
const AT_UMASK: &str = "SPYC_PRIVATE_AT_UMASK";

/// The tests that check what spyc makes is private at whatever umask their
/// process has: its state directory, and each temporary directory it makes.
const AT_ANY_UMASK: &[&str] = &[
    "state::private_tests::what_spyc_writes_in_its_state_is_private",
    "app::tasks::spill_tests::the_capture_spill_is_private",
    "app::image_ops::tests::the_viewer_files_are_private",
    "app::worktree_clean::tests::the_staging_directory_is_private",
    "context::tests::a_context_file_beside_the_launch_directory_is_private",
    "child_io::tests::a_childs_files_are_this_users_alone",
];

/// The tests of the same that read what only Linux shows, a process's open
/// files under `/proc`: a session jar's error file.
#[cfg(target_os = "linux")]
const AT_ANY_UMASK_LINUX: &[&str] =
    &["pane::jar::session_start_tests::checks::a_session_jars_error_file_is_this_users_alone"];
#[cfg(not(target_os = "linux"))]
const AT_ANY_UMASK_LINUX: &[&str] = &[];

/// Every directory spyc makes in its state directory is `0700` and every file
/// `0600`, at whatever umask this process has.
#[test]
fn what_spyc_writes_in_its_state_is_private() {
    let tmp = tempfile::tempdir().unwrap();
    if let Some(umask) = std::env::var_os(AT_UMASK) {
        let umask = u32::from_str_radix(&umask.to_string_lossy(), 8).unwrap();
        // Premise: the umask leaves open what isn't made private.
        let plain = tmp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert_eq!(
            mode(&plain),
            0o777 & !umask,
            "premise: the umask is {umask:03o}"
        );
        println!("at umask {umask:03o}");
    }
    let root = tmp.path().join("spyc");
    write_a_sessions_state(&root);
    let listed = listing(&root);
    assert!(
        listed.len() >= 12,
        "premise: the session wrote its state: {listed:#?}"
    );
    let open: Vec<String> = listed
        .iter()
        .filter(|(_, kind, mode)| match *kind {
            "dir" => *mode != 0o700,
            "file" => *mode != 0o600,
            _ => true,
        })
        .map(|(path, kind, mode)| format!("{kind} {mode:o} {}", path.display()))
        .collect();
    assert!(
        open.is_empty(),
        "open to other users, or not spyc's to make:\n{}",
        open.join("\n")
    );
}

/// Each test of [`AT_ANY_UMASK`] in a copy of the test binary at `umask`.
fn private_at_umask(umask: &str) {
    let out = std::process::Command::new("/bin/sh")
        .args(["-c", &format!("umask {umask} && exec \"$0\" \"$@\"")])
        .arg(std::env::current_exe().unwrap())
        .arg("--exact")
        .args(AT_ANY_UMASK)
        .args(AT_ANY_UMASK_LINUX)
        .args(["--nocapture", "--test-threads=1"])
        .env(AT_UMASK, umask)
        .fork_output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "at umask {umask}:\n{said}");
    assert!(
        said.contains(&format!("at umask {umask}")),
        "the copy ran at another umask:\n{said}"
    );
    let all = format!("{} passed", AT_ANY_UMASK.len() + AT_ANY_UMASK_LINUX.len());
    assert!(
        said.contains(&all),
        "the copy didn't run each test:\n{said}"
    );
}

/// At umask 000 a plain `create_dir_all` makes `0777`.
#[test]
fn what_spyc_makes_is_private_at_umask_000() {
    private_at_umask("000");
}

/// At umask 002 a plain create is open to the user's group, which on the Mac
/// is every local user.
#[test]
fn what_spyc_makes_is_private_at_umask_002() {
    private_at_umask("002");
}

/// At umask 022, the usual one, a plain create is readable by every user.
#[test]
fn what_spyc_makes_is_private_at_umask_022() {
    private_at_umask("022");
}

/// A session file this user didn't make is never read: `spyc -r` would run
/// its commands as this user.
#[test]
fn a_session_file_not_this_users_is_never_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("sessions");
    crate::state::with_state_root(tmp.path(), || save_session(&session(1)).unwrap());
    assert_eq!(
        load_manifests_in(&dir).len(),
        1,
        "premise: this user's is read"
    );
    let read = as_uid(another_user(), || load_manifests_in(&dir));
    assert!(read.is_empty(), "another user's session was read");
}

/// A session file that is a link is never read through, wherever it points.
#[test]
fn a_session_file_that_is_a_link_is_never_read() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    crate::state::with_state_root(&elsewhere, || save_session(&session(1)).unwrap());
    let dir = tmp.path().join("spyc").join("sessions");
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("sessions/1.json"), dir.join("1.json")).unwrap();
    assert!(
        load_manifests_in(&dir).is_empty(),
        "a session was read through a link"
    );
}

/// The prune asks whose spyc saved a session file only of this user's own
/// file, never through a link: a planted one spares nothing.
#[test]
fn the_prune_reads_no_session_file_through_a_link_or_of_another_user() {
    use crate::state::sessions::kept_from_the_prune;
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("2.json");
    // Saved by a running process of this user's, the test's parent, with no
    // start: one the prune spares.
    let json = format!("{{\"pid\": {}}}", std::os::unix::process::parent_id());
    crate::fork_lock::write_file(&real, json).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        kept_from_the_prune(&real),
        "premise: a running spyc's session is spared"
    );
    let link = tmp.path().join("1.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(
        !kept_from_the_prune(&link),
        "a session file was read through a link"
    );
    let theirs = as_uid(another_user(), || kept_from_the_prune(&real));
    assert!(!theirs, "another user's session file was read");
}

/// A folder of the state directory that is a link takes no write: spyc
/// writes nothing through it.
#[test]
fn a_sessions_folder_that_is_a_link_takes_no_save() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("sessions")).unwrap();
    let saved = crate::state::with_state_root(&root, || save_session(&session(1)));
    assert!(saved.is_err(), "a save went through a link");
    assert_eq!(
        std::fs::read_dir(&elsewhere).unwrap().count(),
        0,
        "a file was written through it"
    );
}

/// A consent file this user didn't make opens no startup tabs unasked.
#[test]
fn a_consent_file_not_this_users_opens_no_tabs() {
    use crate::state::tab_consent::{Consent, consent_for, set_consent};
    let tmp = tempfile::tempdir().unwrap();
    let rc = Path::new("/repo/.spycrc.toml");
    crate::state::with_state_root(tmp.path(), || {
        set_consent(rc, &[], true);
        assert_eq!(
            consent_for(rc, &[]),
            Consent::Allowed,
            "premise: this user's is read"
        );
        let theirs = as_uid(another_user(), || consent_for(rc, &[]));
        assert_eq!(theirs, Consent::Unasked, "another user's consent was read");
    });
}

/// A state directory that isn't this user's stops spyc, saying where it is
/// and whose it is.
#[test]
fn a_state_directory_not_this_users_stops_spyc() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    let err = as_uid(another_user(), || settle_root_at(&root))
        .expect_err("spyc ran with another user's state directory");
    let said = format!("{err:#}");
    let owner = format!("uid {}", rustix::process::getuid().as_raw());
    assert!(
        said.contains(&root.display().to_string()),
        "it doesn't say where: {said}"
    );
    assert!(said.contains(&owner), "it doesn't say whose: {said}");
}

/// The state root swapped again and again for a link to another folder after
/// spyc's start checked it, as another user who can write in the folder above
/// it can: nothing spyc writes after the check goes through the link
/// (refuter round 1, F1).
#[cfg(target_os = "linux")]
#[test]
fn a_state_root_swapped_after_its_check_redirects_no_write() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let swapped = tmp.path().join("spyc.alt");
    let victim = tmp.path().join("victim");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&victim).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&victim, &swapped).unwrap();
    settle_root_at(&root).expect("this user's own state directory");
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let flipper = {
        let (done, root, swapped) = (done.clone(), root.clone(), swapped);
        std::thread::spawn(move || {
            let mut flips = 0u64;
            while !done.load(Ordering::Relaxed) {
                rustix::fs::renameat_with(
                    rustix::fs::CWD,
                    &root,
                    rustix::fs::CWD,
                    &swapped,
                    rustix::fs::RenameFlags::EXCHANGE,
                )
                .expect("exchange the state root and the link");
                flips += 1;
            }
            if root.symlink_metadata().unwrap().file_type().is_symlink() {
                rustix::fs::renameat_with(
                    rustix::fs::CWD,
                    &root,
                    rustix::fs::CWD,
                    &swapped,
                    rustix::fs::RenameFlags::EXCHANGE,
                )
                .unwrap();
            }
            flips
        })
    };
    let source = tmp.path().join("source");
    std::fs::write(&source, b"copied in").unwrap();
    crate::state::with_state_root(&root, || {
        for n in 0..2000 {
            let _ =
                crate::state::private::write(&root.join("history"), format!("{n}\n").as_bytes());
            let _ =
                crate::state::private::open_file(&root.join("mcp.log"), rustix::fs::OFlags::APPEND);
            let _ = crate::state::private::make_dir(&root.join("sessions"));
            let _ = crate::state::private::copy_in(&source, &root.join("copied"));
        }
    });
    done.store(true, Ordering::Relaxed);
    let flips = flipper.join().expect("the flipper");
    assert!(flips > 0, "premise: the state root was swapped");
    let wrote: Vec<_> = std::fs::read_dir(&victim)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(
        wrote.is_empty(),
        "spyc wrote through the link swapped in for its state root ({flips} swaps): {wrote:?}"
    );
    assert!(
        root.join("history").symlink_metadata().is_ok(),
        "premise: spyc wrote into its own state root"
    );
}

/// Every file under `root`, a link listed and never followed, with what it
/// holds: a folder's and a link's bytes are empty.
fn contents(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    listing(root)
        .into_iter()
        .map(|(path, kind, _)| {
            let bytes = if kind == "file" {
                std::fs::read(&path).expect("a listed file")
            } else {
                Vec::new()
            };
            (path, bytes)
        })
        .collect()
}

/// The state root renamed away after spyc's start checked and held it, and a
/// link to a folder of the user's put in its place (refuter round 2, F3): the
/// session save and its prune, a session's removal, the stderr logs' sweep,
/// the MCP sidecars' and context files' sweeps and the start's health check
/// write, read and delete nothing in that folder. What they do goes to the
/// root spyc checked.
#[test]
fn nothing_follows_a_link_swapped_in_for_the_held_state_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let moved = tmp.path().join("moved");
    let mine = tmp.path().join("mine");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    // A pid no process has: above any pid_max.
    let gone = 2_000_000_000u32;
    for dir in ["sessions", "stderr", "inventory"] {
        std::fs::create_dir_all(mine.join(dir)).unwrap();
    }
    // The same names in both, so a prune that went by path would remove the
    // user's: more than MAX_SESSIONS in the checked root, so it prunes.
    for top in [&root, &mine] {
        std::fs::create_dir_all(top.join("sessions")).unwrap();
        for n in 1..=24 {
            std::fs::write(
                top.join(format!("sessions/data{n:02}.json")),
                format!("{{\"n\":{n}}}"),
            )
            .unwrap();
        }
    }
    std::fs::set_permissions(
        root.join("sessions"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::write(mine.join("sessions/7.json"), "{}").unwrap();
    std::fs::write(mine.join(format!("stderr/{gone}.log")), "").unwrap();
    std::fs::write(mine.join(format!("mcp-{gone}.root")), "/work").unwrap();
    std::fs::write(mine.join(format!(".spyc-context-{gone}.json")), "{}").unwrap();
    std::fs::write(mine.join("inventory/orphan.json"), "{}").unwrap();
    std::fs::write(mine.join("sessions/bad.json"), "not json").unwrap();
    settle_root_at(&root).expect("this user's own state directory");
    std::fs::rename(&root, &moved).unwrap();
    std::os::unix::fs::symlink(&mine, &root).unwrap();
    let before = contents(&mine);
    crate::state::with_state_root(&root, || {
        for id in 1..=3 {
            let _ = save_session(&session(id));
        }
        let _ = save_session_durably(&session(4));
        let _ = crate::state::sessions::remove_session(7);
        crate::stderr_capture::prune();
        crate::mcp::sweep_orphan_root_markers(&root, std::process::id());
        crate::context::sweep_orphan_context_files(&root, std::process::id());
        crate::state::health::check(&root);
    });
    assert_eq!(
        contents(&mine),
        before,
        "spyc wrote, or deleted, through the link swapped in for its state root"
    );
    assert!(
        moved.join("sessions/4.json").is_file(),
        "premise: the save went to the state root spyc checked"
    );
    assert!(
        std::fs::read_dir(moved.join("sessions")).unwrap().count() < 28,
        "premise: the prune ran in the state root spyc checked"
    );
}

/// A jar's binary in the state directory's store is run through the root
/// spyc's start checked and holds: with the root swapped for a link to a
/// folder that holds another file in the same place, the path spyc runs
/// names the checked file (refuter round 2, F3).
#[cfg(target_os = "linux")]
#[test]
fn a_store_binary_is_run_from_the_held_state_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let mine = tmp.path().join("mine");
    let entry = Path::new("jar-bin/e/spyc-jar");
    for (top, text) in [(&root, "checked"), (&mine, "planted")] {
        std::fs::create_dir_all(top.join(entry).parent().unwrap()).unwrap();
        std::fs::write(top.join(entry), text).unwrap();
        std::fs::set_permissions(top.join(entry), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for dir in [root.clone(), root.join("jar-bin"), root.join("jar-bin/e")] {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    settle_root_at(&root).expect("this user's own state directory");
    std::fs::rename(&root, tmp.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(&mine, &root).unwrap();
    let run =
        crate::state::with_state_root(&root, || crate::state::private::run_path(&root.join(entry)))
            .expect("the checked binary");
    assert_eq!(
        std::fs::read_to_string(&run).unwrap(),
        "checked",
        "spyc would run {} through the link swapped in for its state root",
        run.display()
    );
}

/// A binary in the state directory's store is never run when it, or a
/// folder on its way, isn't this user's own: the run is refused.
#[test]
fn a_store_binary_not_this_users_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let entry = root.join("jar-bin/e/spyc-jar");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "a binary").unwrap();
    for dir in [root.clone(), root.join("jar-bin"), root.join("jar-bin/e")] {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o700)).unwrap();
    let e = crate::state::with_state_root(&root, || {
        as_uid(another_user(), || crate::state::private::run_path(&entry))
    });
    let e = match e {
        Ok(path) => panic!("another user's binary would run: {}", path.display()),
        Err(e) => e,
    };
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied, "{e}");
}

/// A folder above the state root and below `$HOME` that is another user's
/// stops spyc, naming it and its owner: that user could swap the state root
/// for a link (refuter round 1, F1).
#[test]
fn a_folder_above_the_state_root_of_another_users_stops_spyc() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let state = home.join(".local").join("state");
    let root = state.join("spyc");
    std::fs::create_dir_all(&root).unwrap();
    let e = as_uid(another_user(), || {
        crate::state::private::settle_root_in(&root, Some(&home))
    })
    .expect_err("another user's folder above the state root");
    let said = format!("{e:#}");
    assert!(
        said.contains(&format!("{} above it belongs to", state.display())),
        "it doesn't name the folder and its owner: {said}"
    );
}

/// A link in the state directory, another user's at `<state>/sessions` say,
/// stops spyc at its start, naming the link and who made it, as a folder
/// there that isn't this user's does (refuter round 1, F2).
#[test]
fn a_link_in_the_state_directory_stops_spyc() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = root.join("sessions");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let e = settle_root_at(&root).expect_err("a link in the state directory");
    let said = format!("{e:#}");
    assert!(
        said.contains(&link.display().to_string()),
        "it doesn't say where: {said}"
    );
    let owner = crate::state::private::owner_name(rustix::process::getuid().as_raw());
    assert!(said.contains(&owner), "it doesn't say whose: {said}");
}

/// A log of this user's that group or other could write, left `0664` by an
/// older spyc at umask 002, isn't trusted: spyc moves it aside and starts a
/// new one, so a line another member of the group added is never read back.
#[test]
fn a_log_others_could_write_is_moved_aside_not_trusted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let events = root.join("events");
    std::fs::create_dir_all(&events).unwrap();
    for dir in [&root, &events] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let log = events.join("S.log");
    std::fs::write(&log, "planted by another member of the group\n").unwrap();
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o664)).unwrap();
    crate::state::with_state_root(&root, || {
        crate::state::event_log::append(&events, &log, &["mine".to_string()])
    })
    .expect("an append");
    let text = crate::state::private::read_to_string(&log).expect("the log, this user's alone");
    assert!(
        !text.contains("planted"),
        "a line another user could write was read back: {text:?}"
    );
    assert!(text.contains("mine"), "premise: the append wrote: {text:?}");
}

/// An old `command_history` that group or other could write, with a line
/// another member of the group added, isn't read back, before or after spyc
/// adds to it.
#[test]
fn an_old_command_history_others_could_write_is_not_read_back() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let history = root.join("command_history");
    std::fs::write(
        &history,
        "sort name\nplanted by another member of the group\n",
    )
    .unwrap();
    std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o664)).unwrap();
    let (first, again) = crate::state::with_state_root(&root, || {
        let mut first = crate::state::History::load_file("command_history");
        let seen = first.entries().to_vec();
        first.push("sort size");
        (seen, crate::state::History::load_file("command_history"))
    });
    assert!(
        !first.iter().any(|e| e.contains("planted")),
        "read at the start: {first:?}"
    );
    assert!(
        !again.entries().iter().any(|e| e.contains("planted")),
        "read back after an add: {:?}",
        again.entries()
    );
}

/// An old `command_history` that group or other could write, as an older
/// spyc left it at umask 002, read at a start and rewritten whole as the
/// user adds to it, is moved aside, said once, never emptied: its lines are
/// kept in `command_history.open-to-others`, and the new file holds none of
/// them (refuter round 2, F4).
#[test]
fn an_old_command_history_others_could_write_is_moved_aside_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let history = root.join("command_history");
    let old = "upgrade\nplanted by another member of the group\n";
    std::fs::write(&history, old).unwrap();
    std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o664)).unwrap();
    crate::state::with_state_root(&root, || {
        crate::state::History::load_file("command_history").push("q");
    });
    let aside = root.join("command_history.open-to-others");
    assert_eq!(
        std::fs::read_to_string(&aside).ok().as_deref(),
        Some(old),
        "the old history wasn't kept whole beside the new one"
    );
    let now = std::fs::read_to_string(&history).expect("the new history");
    assert!(
        !now.contains("upgrade") && !now.contains("planted"),
        "the new history holds the old one's lines: {now:?}"
    );
    assert!(now.contains('q'), "premise: the add was written: {now:?}");
}

/// A second file found open to others in the same place, at a later start,
/// is moved aside beside the first, never over it: the first one's bytes are
/// kept.
#[test]
fn a_second_file_moved_aside_never_replaces_the_first() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let log = root.join("mcp.log");
    for text in ["the first\n", "the second\n"] {
        std::fs::write(&log, text).unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o664)).unwrap();
        crate::state::with_state_root(&root, || {
            crate::state::private::open_file(&log, rustix::fs::OFlags::APPEND)
        })
        .expect("an append");
    }
    let mut kept: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().contains(".open-to-others"))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    kept.sort();
    assert_eq!(
        kept,
        ["the first\n", "the second\n"],
        "a file moved aside was replaced by a later one"
    );
}

/// A state directory of this user's, and a folder in it, left open to others
/// is closed to `0700`.
#[test]
fn an_open_state_directory_of_this_users_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    for dir in [&root, &sessions] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    }
    settle_root_at(&root).expect("this user's own state directory");
    assert_eq!(mode(&root), 0o700, "the state directory was left open");
    assert_eq!(mode(&sessions), 0o700, "a folder in it was left open");
}

/// One check decides which directories spyc trusts: the jars' place and the
/// state directory share it, and no second copy is written.
#[test]
fn one_check_decides_which_directories_spyc_trusts() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = crate::size_guard::rust_sources(repo);
    assert!(sources.len() > 100, "premise: the sources were read");
    let defined: Vec<&str> = sources
        .iter()
        .filter(|(path, _)| path.starts_with("src/"))
        .filter(|(_, src)| {
            crate::guard_support::code_only(&crate::guard_support::production_half(src))
                .contains("fn private_dir(")
        })
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(
        defined,
        ["src/state/private.rs"],
        "the check is written more than once, or moved"
    );
    let place = crate::guard_support::production_half(include_str!("../pane/jar/place.rs"));
    assert!(
        place.contains("pub use crate::state::private::private_dir;"),
        "the jars' place doesn't use the state directory's check"
    );
    // The jar crate, below spyc, holds the rule; spyc and the jar's own
    // command line both go through it.
    let code =
        |src: &str| crate::guard_support::code_only(&crate::guard_support::production_half(src));
    let jar_store = code(include_str!("../../crates/spyc-jar/src/store.rs"));
    let jar_cli = code(include_str!("../../crates/spyc-jar/src/cli.rs"));
    let state = code(include_str!("private.rs"));
    assert!(
        jar_store.contains("fn trusted("),
        "the jar crate doesn't hold the rule"
    );
    for (name, src) in [
        ("the jar's command line", &jar_cli),
        ("the state helper", &state),
    ] {
        assert!(
            src.contains("trust_dir("),
            "{name} doesn't check a directory through the jar crate's rule"
        );
    }
    assert!(
        !jar_cli.contains("0o077"),
        "the jar's command line writes the rule again"
    );
}

/// A socket spyc won't connect to is refused saying why: its directory open
/// to others, or a link in its place.
#[test]
fn a_refused_socket_says_why() {
    let tmp = tempfile::tempdir().unwrap();
    let open = tmp.path().join("open");
    std::fs::create_dir(&open).unwrap();
    let sock = open.join("mcp-1.sock");
    let _listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = crate::state::private::connect(&sock).expect_err("a socket in an open directory");
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(e.to_string().contains("is open to others"), "{e}");
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o700)).unwrap();
    crate::state::private::connect(&sock).expect("premise: this user's own socket is reached");
    let linked = open.join("mcp-2.sock");
    std::os::unix::fs::symlink(&sock, &linked).unwrap();
    let e = crate::state::private::connect(&linked).expect_err("a socket through a link");
    assert!(e.to_string().contains("isn't a socket"), "{e}");
    let gone = open.join("mcp-3.sock");
    assert_eq!(
        crate::state::private::connect(&gone)
            .expect_err("no socket")
            .kind(),
        std::io::ErrorKind::NotFound,
        "a socket that isn't there keeps its own error, so discovery prunes it"
    );
}

/// A FIFO planted in the state directory holds up no read and no write: the
/// helper refuses it at once, rather than waiting for a writer or a reader
/// at its other end.
#[test]
fn a_fifo_in_the_state_directory_holds_up_no_read_or_write() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let sessions = root.join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    for dir in [&root, &sessions] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let session = sessions.join("1.json");
    let log = root.join("mcp.log");
    for fifo in [&session, &log] {
        let made = std::process::Command::new("mkfifo")
            .arg(fifo)
            .fork_status()
            .expect("run mkfifo");
        assert!(made.success(), "premise: a FIFO at {}", fifo.display());
    }
    let (tx, answers) = std::sync::mpsc::channel();
    let (at, state) = (session.clone(), root);
    std::thread::spawn(move || {
        let read =
            crate::state::private::read_to_string(&at).map_err(|e| (e.kind(), e.to_string()));
        let _ = tx.send(("read", read.map(|_| ())));
        let wrote = crate::state::with_state_root(&state, || {
            crate::state::private::open_file(&state.join("mcp.log"), rustix::fs::OFlags::APPEND)
        })
        .map_err(|e| (e.kind(), e.to_string()));
        let _ = tx.send(("write", wrote.map(|_| ())));
    });
    let mut said = Vec::new();
    crate::patience::until_seen(
        "the state helper's answer at a FIFO",
        std::time::Duration::from_millis(10),
        || {
            said.extend(answers.try_iter());
            said.len() == 2
        },
        || {
            // A writer that doesn't wait gets in only while a reader waits.
            let waiting = rustix::fs::open(
                session.as_path(),
                rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::NONBLOCK,
                rustix::fs::Mode::empty(),
            )
            .is_ok();
            format!(
                "a read waits at the FIFO {} for a writer: {waiting}",
                session.display()
            )
        },
    );
    for (what, answer) in said {
        let Err((kind, why)) = answer else {
            panic!("a {what} at a FIFO was let through");
        };
        assert_eq!(kind, std::io::ErrorKind::PermissionDenied, "{what}: {why}");
        assert!(why.contains("isn't a plain file"), "{what}: {why}");
    }
}

/// A file in the state directory with a second link, as another user in its
/// group can plant on macOS (which has no `protected_hardlinks`) to a file of
/// this user's elsewhere, is never appended to or read: the file it shares
/// stays as it was, and the next write starts a new one (refuter round 3,
/// finding 3; condition 3's "refuses a link").
#[test]
fn a_state_file_with_a_second_link_is_never_written_through() {
    use std::io::Write as _;
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let victim = tmp.path().join("victim-rc");
    std::fs::write(&victim, "VICTIM RC\n").unwrap();
    std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o600)).unwrap();
    for name in ["mcp.log", "history"] {
        std::fs::hard_link(&victim, root.join(name)).unwrap();
    }
    settle_root_at(&root).expect("this user's own state directory");
    crate::state::with_state_root(&root, || {
        if let Ok(mut log) =
            crate::state::private::open_file(&root.join("mcp.log"), rustix::fs::OFlags::APPEND)
        {
            let _ = log.write_all(b"appended\n");
        }
        let read = crate::state::private::read(&root.join("history"));
        assert!(
            read.is_err(),
            "a file with a second link was read: {read:?}"
        );
    });
    assert_eq!(
        std::fs::read_to_string(&victim).unwrap(),
        "VICTIM RC\n",
        "spyc wrote through a hard link into the file it shares"
    );
    let log = root.join("mcp.log");
    assert!(
        log.symlink_metadata().is_err() || log.metadata().unwrap().nlink() == 1,
        "the linked name is still in use"
    );
}

/// The user's own state file left open to its group by an older spyc, which
/// someone in the group linked out of the state folder while that folder was
/// open: moved aside at its first open, it is closed through both names, as
/// the one-link file beside it is, so whoever made the link can neither
/// rewrite nor read it.
#[test]
fn a_file_moved_aside_for_a_link_out_of_the_state_folder_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir(&root).unwrap();
    for (name, was) in [("history", 0o664), ("mcp.log", 0o640)] {
        let path = root.join(name);
        std::fs::write(&path, name).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(was)).unwrap();
        std::fs::hard_link(&path, tmp.path().join(format!("kept-{name}"))).unwrap();
    }
    settle_root_at(&root).expect("this user's own state directory");
    crate::state::with_state_root(&root, || {
        let read = crate::state::private::read(&root.join("history"));
        assert!(read.is_err(), "premise: a linked file was read: {read:?}");
        crate::state::private::open_file(&root.join("mcp.log"), rustix::fs::OFlags::APPEND)
            .expect("a new log");
    });
    for name in ["history", "mcp.log"] {
        let kept = tmp.path().join(format!("kept-{name}"));
        assert_eq!(mode(&kept), 0o600, "{name} is still open to its group");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), name);
        let aside = root.join(format!("{name}.open-to-others"));
        assert_eq!(
            std::fs::read_to_string(aside).unwrap(),
            name,
            "{name} wasn't kept"
        );
    }
}
