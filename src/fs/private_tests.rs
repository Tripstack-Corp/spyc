//! What [`super::private`] promises: state folders `0700` and state files
//! `0600` at any umask, a state file read only when it is a plain file of this
//! user's, and a state root that is a link or another user's stopping spyc.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::private::{
    as_uid, check_state_root, create_file, read_own, read_own_to_string, tighten_state_dirs,
};

/// A uid that isn't this user's.
fn someone_else() -> u32 {
    rustix::process::getuid().as_raw() + 1
}

fn mode(path: &Path) -> u32 {
    path.symlink_metadata().expect("it exists").mode() & 0o7777
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

#[test]
fn a_fifo_is_refused_at_once_rather_than_read() {
    let tmp = tempfile::tempdir().unwrap();
    let fifo = tmp.path().join("1.json");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("mkfifo runs");
    assert!(made.success(), "mkfifo made it");
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    std::thread::spawn(move || {
        let _ = tx.send(read_own(&path).map_err(|e| e.to_string()));
    });
    let answer = rx.recv_timeout(Duration::from_secs(5));
    if answer.is_err() {
        // Lets the blocked read go before the test fails.
        let _ = std::fs::OpenOptions::new().write(true).open(&fifo);
    }
    let answer = answer.expect("the read of a FIFO returns at once, not blocked");
    let why = answer.expect_err("a FIFO isn't read");
    assert!(why.contains("isn't a plain file"), "says why: {why}");
}

/// Another user's `0600` file fails at its open, before its owner is looked
/// at, and the user has to be told which file that was.
#[test]
fn a_file_closed_to_this_user_is_refused_by_name() {
    if rustix::process::getuid().is_root() {
        return; // root opens it
    }
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("1.json");
    std::fs::write(&file, "{}").unwrap();
    set_mode(&file, 0);

    let why = read_own_to_string(&file).expect_err("it can't be opened");
    assert_eq!(why.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(why.to_string().contains("1.json"), "names the file: {why}");
}

#[test]
fn a_link_is_refused_on_read_and_names_itself_a_link() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("crafted.json");
    std::fs::write(&target, "{}").unwrap();
    let link = tmp.path().join("1.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let why = read_own_to_string(&link).expect_err("a link isn't read");
    assert!(why.to_string().contains("is a link"), "says why: {why}");
    assert!(why.to_string().contains("1.json"), "names the file: {why}");
}

#[test]
fn another_users_file_is_refused_on_read() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("1.json");
    std::fs::write(&file, "{}").unwrap();

    let why = as_uid(someone_else(), || read_own(&file)).expect_err("not this user's");
    assert!(why.to_string().contains("isn't yours"), "says why: {why}");
    assert_eq!(read_own(&file).expect("this user's own reads"), b"{}");
}

#[test]
fn creating_a_file_refuses_a_link_planted_at_its_name_and_leaves_the_target_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("victim.txt");
    std::fs::write(&target, "keep me").unwrap();
    set_mode(&target, 0o644);
    let planted = tmp.path().join("debug.log");
    std::os::unix::fs::symlink(&target, &planted).unwrap();

    let opened = create_file(&planted, rustix::fs::OFlags::TRUNC);
    assert!(opened.is_err(), "a link at the name is refused");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep me");
    assert_eq!(mode(&target), 0o644);
}

#[test]
fn creating_a_file_an_older_spyc_left_0644_tightens_it_to_0600() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("debug.log");
    std::fs::write(&file, "older lines\n").unwrap();
    set_mode(&file, 0o644);

    drop(create_file(&file, rustix::fs::OFlags::APPEND).expect("opens"));
    assert_eq!(mode(&file), 0o600);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "older lines\n");
}

/// A 2.4.0 state root: `0755` folders, `0644` files, a session, a mark, the
/// history and a graveyard entry.
fn older_install(root: &Path) -> Vec<PathBuf> {
    let files = [
        "sessions/1797910620507.json",
        "marks.toml",
        "history",
        "graveyard/0190a1b2.tar.zst",
        "graveyard/0190a1b2.json",
    ];
    for name in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, name).unwrap();
        set_mode(&path, 0o644);
    }
    for dir in [
        root.to_path_buf(),
        root.join("sessions"),
        root.join("graveyard"),
    ] {
        set_mode(&dir, 0o755);
    }
    files.iter().map(|f| root.join(f)).collect()
}

#[test]
fn at_start_an_older_installs_folders_and_files_are_closed_and_nothing_is_lost() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    let files = older_install(&root);

    tighten_state_dirs(&root);

    for dir in [root.clone(), root.join("sessions"), root.join("graveyard")] {
        assert_eq!(mode(&dir), 0o700, "{} is closed", dir.display());
    }
    for file in &files {
        assert_eq!(mode(file), 0o600, "{} is closed", file.display());
        let name = file.strip_prefix(&root).unwrap().to_str().unwrap();
        assert_eq!(
            std::fs::read_to_string(file).unwrap(),
            name,
            "kept as it was"
        );
    }
}

#[test]
fn at_start_a_link_or_another_users_folder_in_the_state_root_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir_all(&root).unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    set_mode(&elsewhere, 0o755);
    std::os::unix::fs::symlink(&elsewhere, root.join("sessions")).unwrap();

    tighten_state_dirs(&root);
    assert_eq!(
        mode(&elsewhere),
        0o755,
        "what a link points at is left alone"
    );
    assert_eq!(mode(&root), 0o700, "the root itself is closed");

    set_mode(&root, 0o755);
    as_uid(someone_else(), || tighten_state_dirs(&root));
    assert_eq!(mode(&root), 0o755, "another user's folder is left alone");
}

/// Someone in the group linked the user's own stored copy out of the state
/// folder under an older spyc: left open, they could still rewrite it.
#[test]
fn at_start_the_users_own_stored_copy_linked_from_outside_is_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let graveyard = tmp.path().join("spyc/graveyard");
    std::fs::create_dir_all(&graveyard).unwrap();
    let stored = graveyard.join("0190a1b2.tar.zst");
    std::fs::write(&stored, "entry").unwrap();
    set_mode(&stored, 0o664);
    let outside = tmp.path().join("kept");
    std::fs::hard_link(&stored, &outside).unwrap();

    tighten_state_dirs(&tmp.path().join("spyc"));
    assert_eq!(mode(&stored), 0o600, "the stored copy is closed");
    assert_eq!(mode(&outside), 0o600, "and so is its other name");
    assert_eq!(std::fs::read_to_string(&stored).unwrap(), "entry");
}

#[test]
fn a_state_root_reached_through_a_linked_folder_above_it_is_used_and_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let real_local = tmp.path().join("disk/local");
    let root_on_disk = real_local.join("state/spyc");
    let files = older_install(&root_on_disk);
    std::os::unix::fs::symlink(&real_local, tmp.path().join(".local")).unwrap();
    let root = tmp.path().join(".local/state/spyc");

    check_state_root(&root).expect("a link above the state root is the user's choice");
    tighten_state_dirs(&root);
    assert_eq!(mode(&root_on_disk), 0o700);
    assert_eq!(mode(&root_on_disk.join("sessions")), 0o700);
    assert!(files.iter().all(|f| mode(f) == 0o600));
}

#[test]
fn a_state_root_that_is_a_link_stops_spyc_naming_the_folder_and_why() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("shared/spyc");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let root = tmp.path().join("state/spyc");
    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &root).unwrap();

    let why = check_state_root(&root).expect_err("spyc stops").to_string();
    assert!(why.contains(&root.display().to_string()), "names it: {why}");
    assert!(why.contains("is a link"), "says why: {why}");
    assert_eq!(
        std::fs::read_dir(&elsewhere).unwrap().count(),
        0,
        "nothing written"
    );
}

#[test]
fn a_state_root_of_another_user_stops_spyc_naming_the_folder_and_why() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("spyc");
    std::fs::create_dir_all(&root).unwrap();

    let why = as_uid(someone_else(), || check_state_root(&root))
        .expect_err("spyc stops")
        .to_string();
    assert!(why.contains(&root.display().to_string()), "names it: {why}");
    assert!(why.contains("belongs to uid"), "says why: {why}");
    check_state_root(&root).expect("this user's own folder is used");
    check_state_root(&tmp.path().join("missing")).expect("a missing one is made later");
}

/// Set for the child run of [`umask_000_child`]: the state root it writes.
const CHILD_ROOT: &str = "SPYC_TEST_UMASK_CHILD_ROOT";

/// The umask is the whole process's, so this runs every writer in a child
/// run of this test binary, at umask `000`.
#[test]
fn at_umask_000_every_state_writer_leaves_only_private_folders_and_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("state/spyc");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "fs::private_tests::umask_000_child",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ROOT, &root)
        .output()
        .expect("the child runs");
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains("1 passed"), "the child ran: {said}");
    assert!(out.status.success(), "{said}");
}

#[test]
#[ignore = "run by at_umask_000_every_state_writer_leaves_only_private_folders_and_files"]
fn umask_000_child() {
    let Some(root) = std::env::var_os(CHILD_ROOT).map(PathBuf::from) else {
        return;
    };
    rustix::process::umask(rustix::fs::Mode::empty());
    let scratch = root.parent().unwrap().parent().unwrap().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let yanked = scratch.join("notes.txt");
    std::fs::write(&yanked, "yanked").unwrap();
    set_mode(&yanked, 0o644);

    let mut open = Vec::new();
    crate::state::with_state_root(&root, || {
        write_every_state_file(&root, &scratch, &yanked);
        open.extend(temp_folders_open_to_others());
    });

    let mut seen = 0;
    walk(&root, &mut |path, meta| {
        seen += 1;
        let m = meta.mode() & 0o7777;
        let fine = if meta.is_dir() {
            m == 0o700
        } else {
            m | 0o7700 == 0o7700
        };
        if !fine {
            open.push(format!("{:o} {}", m, path.display()));
        }
    });
    assert!(seen >= 30, "the writers wrote: only {seen} entries");
    assert!(
        open.is_empty(),
        "open to others at umask 000:\n{}",
        open.join("\n")
    );
}

fn walk(dir: &Path, each: &mut dyn FnMut(&Path, &std::fs::Metadata)) {
    let meta = dir.symlink_metadata().unwrap();
    each(dir, &meta);
    if meta.is_dir() {
        for entry in std::fs::read_dir(dir).unwrap() {
            walk(&entry.unwrap().path(), each);
        }
    }
}

fn write_every_state_file(root: &Path, scratch: &Path, yanked: &Path) {
    use crate::state::*;
    let mut marks = Marks::default();
    marks.set(
        'a',
        Mark {
            dir: scratch.to_path_buf(),
            focus: None,
        },
    );
    marks.save().unwrap();
    Harpoon::load(scratch).save().unwrap();
    History::load().push("ls");
    let mut learned = Learned::default();
    learned.record("make", 5);
    learned.save().unwrap();
    let mut frecency = Frecency::default();
    frecency.record(scratch);
    frecency.save().unwrap();
    let mut positions = pager_positions::PagerPositions::default();
    positions.record(yanked, 3);
    positions.save().unwrap();
    skill_prompt::decline("fingerprint");
    tab_consent::set_consent(&scratch.join(".spycrc.toml"), &[], true);
    wiring_consent::set(sessions::AgentKind::Claude, Some(true));
    let session = sessions::Manifest::one_project(1, 1, "S1", "/w/proj", Vec::new());
    sessions::save_session(&session).unwrap();
    crate::context::write_context_file(&root.join(".spyc-context-1.json"), &context(scratch))
        .unwrap();
    graveyard::Graveyard::write_entry(yanked).unwrap();
    Inventory::new().yank(yanked).unwrap();
    drop(open_state_file_append("debug.log").expect("the debug log opens"));
    drop(crate::stderr_capture::open_log(&root.join("stderr")).unwrap());
    crate::mcp::record_roots(&[scratch]);
    crate::mcp::start_status_trace();
    stream_an_archive(scratch, &root.join("archives/1-abc"));
}

fn context(dir: &Path) -> crate::context::SpycContext {
    crate::context::SpycContext {
        root: dir.to_path_buf(),
        cwd: dir.to_path_buf(),
        cursor_file: None,
        picks: Vec::new(),
        inventory: Vec::new(),
        filter: None,
        git_branch: None,
        project_home: None,
        search_root: None,
        session_name: "S1".into(),
        pid: 1,
        version: String::new(),
        archive_mounts: Vec::new(),
    }
}

/// A `.tar.gz` with a nested member, mounted into `staging`.
fn stream_an_archive(scratch: &Path, staging: &Path) {
    let archive = scratch.join("pkg.tar.gz");
    let gz = flate2::write::GzEncoder::new(
        std::fs::File::create(&archive).unwrap(),
        flate2::Compression::default(),
    );
    let mut tar = tar::Builder::new(gz);
    for (name, data, mode) in [
        ("src/lib/a.rs", &b"fn a() {}"[..], 0o644),
        ("run.sh", b"#!/bin/sh\n", 0o755),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        tar.append_data(&mut header, name, data).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap();
    crate::archive::read::stream_mount(
        &archive,
        crate::archive::ArchiveFormat::TarGz,
        staging,
        u64::MAX,
        1000,
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap();
}

/// The folders spyc makes outside its state root, and the files in them,
/// that others could open.
fn temp_folders_open_to_others() -> Vec<String> {
    let mut open = Vec::new();
    let mut check = |what: &str, path: &Path, want: u32| {
        let m = mode(path);
        if m != want {
            open.push(format!("{m:o} {what} {}", path.display()));
        }
    };
    let spill = crate::app::tasks::capture_spill_dir().unwrap();
    check("the ! capture's folder", spill.path(), 0o700);
    let capture = crate::app::tasks::capture_spill_in(spill.path()).unwrap();
    check("a ! capture's file", &capture.path, 0o600);
    let pager = crate::ui::pager::PagerView::new_plain("t", vec!["line".into()]);
    let edit = pager.write_edit_copy(spill.path()).unwrap();
    check("a pager's file for $EDITOR", &edit, 0o600);
    let staging = crate::app::worktree_clean::removal_staging().unwrap();
    check("the safe-remove staging folder", &staging, 0o700);
    std::fs::remove_dir_all(&staging).unwrap();
    let trash = crate::state::graveyard::trash_staging().unwrap();
    check("the graveyard's empty-to-trash folder", trash.path(), 0o700);
    open
}
