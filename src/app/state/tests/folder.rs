//! Opening a folder: the read half touches the disk and knows no `AppState`,
//! and the install half touches none (#60).

use super::*;
use crate::app::state::Side;
use crate::app::state::folder::FolderRead;
use crate::fs::read_watch::ReadWatch;
use crate::git::test_support::run_git;
use crate::ui::list_view::GitFileStatus;
use std::collections::HashMap;
use std::path::Path;
use std::time::SystemTime;

/// A repository with work not committed in `sub`: `changed.txt` edited and
/// `gone.txt` deleted. Its worktree is locked, as a claim leaves it.
fn busy_repo(root: &Path) -> PathBuf {
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    run_git(root, &["init", "-q", "--initial-branch=main"]);
    for name in ["changed.txt", "gone.txt", "same.txt"] {
        std::fs::write(sub.join(name), "v1\n").unwrap();
    }
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-q", "-m", "c1"]);
    std::fs::write(sub.join("changed.txt"), "version two\n").unwrap();
    std::fs::remove_file(sub.join("gone.txt")).unwrap();
    std::fs::write(root.join(".git/locked"), "claimed").unwrap();
    sub
}

/// All that opening a folder leaves in the focused column.
#[derive(Debug, PartialEq)]
struct Opened {
    dir: PathBuf,
    rows: Vec<(String, bool)>,
    info: Option<String>,
    files: HashMap<String, GitFileStatus>,
    repo: [Option<PathBuf>; 3],
    locked: bool,
    poll_key: Option<(SystemTime, SystemTime)>,
    head: Option<(PathBuf, SystemTime, String)>,
    walks: Vec<(u64, PathBuf)>,
    excludes: Vec<(PathBuf, Option<SystemTime>)>,
    walked_here: bool,
    owes_a_walk: bool,
    prev_dir: Option<PathBuf>,
}

fn opened(s: &AppState) -> Opened {
    let col = s.cur();
    let cache = &col.git_cache;
    Opened {
        dir: col.listing.dir.clone(),
        rows: col
            .rows
            .iter()
            .map(|row| (row.display.clone(), row.deleted))
            .collect(),
        info: col.git.info.clone(),
        files: col.git.files.clone(),
        repo: [
            cache.current_repo_root.clone(),
            cache.current_gitdir.clone(),
            cache.current_config_path.clone(),
        ],
        locked: cache.worktree_locked,
        poll_key: cache.git_poll_cache,
        head: cache.head_branch_cache.clone(),
        walks: cache
            .pending_git_requests
            .iter()
            .map(|r| (r.generation, r.repo_root.clone()))
            .collect(),
        excludes: cache.excludes.files().to_vec(),
        walked_here: cache.walked_here,
        owes_a_walk: cache.pending_worktree_rewalk,
        prev_dir: s.active_project().prev_dir.clone(),
    }
}

/// The folder and its repository are deleted between the read and the
/// install, and the column ends up as `chdir` leaves it with both in place:
/// whatever the install half looked up on disk would be missing.
fn installs_without_the_disk(git_worker: bool) {
    let (tmp, state_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let root = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
    let sub = busy_repo(&root);
    crate::state::with_state_root(state_dir.path(), || {
        let mut expected = test_state();
        expected.git_worker_available = git_worker;
        expected.chdir_side(Side::Left, &sub).unwrap();
        let expected = opened(&expected);
        std::fs::remove_file(state_dir.path().join("frecency.json"))
            .expect("the user's chdir is recorded as a visit");

        let mut s = test_state();
        s.git_worker_available = git_worker;
        let watch = ReadWatch::counting(&sub);
        let read = s.folder_request(Side::Left, &sub).read().unwrap();
        assert_eq!(watch.reads(), 1, "the read half lists the folder");
        std::fs::remove_dir_all(&root).unwrap();
        let on_disk = s.install_folder(Side::Left, read).unwrap();

        assert_eq!(opened(&s), expected);
        assert_eq!(watch.reads(), 1, "the install half lists nothing");
        assert_eq!(on_disk, Some(sub.clone()));
        assert!(
            !state_dir.path().join("frecency.json").exists(),
            "the install half saves no visit"
        );

        // The comparison is worth something only if there was much to read.
        assert_eq!(expected.dir, sub);
        assert_eq!(expected.repo[1], Some(root.join(".git")));
        assert!(expected.locked && expected.poll_key.is_some() && expected.head.is_some());
        assert!(expected.walked_here && !expected.owes_a_walk);
        if git_worker {
            assert_eq!(expected.info.as_deref(), Some("main"));
            assert_eq!(expected.walks, [(1, root.clone())]);
        } else {
            assert_eq!(expected.info.as_deref(), Some("main*"));
            assert_eq!(expected.excludes.len(), 2);
            assert!(expected.files.contains_key("changed.txt"));
            assert!(expected.rows.contains(&("gone.txt".to_string(), true)));
        }
    });
}

#[test]
fn a_folder_already_read_installs_with_the_disk_gone() {
    installs_without_the_disk(false);
}

#[test]
fn a_folder_already_read_installs_with_the_disk_gone_and_asks_the_git_worker() {
    installs_without_the_disk(true);
}

/// The status a column holds can have the right key and still lack an edit,
/// made where nothing was heard. Coming from elsewhere in the repository, the
/// read walks again; with a git worker, the install asks for that walk.
#[test]
fn an_edit_that_went_unheard_is_walked_for() {
    for git_worker in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        let sub = busy_repo(&root);
        let other = root.join("other");
        std::fs::create_dir(&other).unwrap();
        let mut s = test_state();
        for dir in [&sub, &other] {
            let read = s.folder_request(Side::Left, dir).read().unwrap();
            s.install_folder(Side::Left, read).unwrap();
        }
        s.git_worker_available = git_worker;
        let held = s.cur().git_cache.git_poll_cache;
        std::fs::write(sub.join("same.txt"), "edited unheard\n").unwrap();

        let read = s.folder_request(Side::Left, &sub).read().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        s.install_folder(Side::Left, read).unwrap();

        let now = opened(&s);
        assert!(held.is_some() && now.poll_key == held, "premise: same key");
        assert!(now.walked_here && !now.owes_a_walk);
        assert_eq!(now.files.contains_key("same.txt"), !git_worker);
        assert_eq!(now.walks.len(), usize::from(git_worker));
    }
}

#[test]
fn an_archive_closed_between_the_read_and_the_install_moves_nothing() {
    let mut s = test_state();
    let before = opened(&s);
    let read = FolderRead::InMount(PathBuf::from("/tmp/test/pkg.zip/inner"));
    let e = s.install_folder(Side::Left, read).unwrap_err();
    assert!(
        format!("{e:#}").contains("/tmp/test/pkg.zip/inner"),
        "{e:#}"
    );
    assert_eq!(opened(&s), before);
}

/// The tests that delete the folder prove that nothing the install reads
/// changes what it installs; this keeps out a read whose answer happens not to
/// matter there. A call it can't follow is the reader's to check.
#[test]
fn the_install_half_names_nothing_that_reads_the_disk() {
    const READS: &[&str] = &[
        "std::fs",
        "Listing::read",
        "Listing::",
        ".read()",
        "canonical",
        "metadata(",
        ".exists()",
        ".is_dir()",
        ".is_file()",
        "crate::git::discovery",
        "crate::git::worktree",
        "poll_key(",
        "repo_status(",
        "walk_status(",
        "find_repo_root(",
        "RepoPlace::read",
        "read_head_branch(",
        "look_here(",
        "GitLook::read(",
        "set_repo_root(",
        "update_repo_root(",
        "Stamp::of(",
        "is_current(",
        "compute_git_",
        "git_file_statuses_cached(",
        "frecency",
        "refresh_listing",
        "chdir_side(",
    ];
    let source = crate::guard_support::production_half(include_str!("../folder/install.rs"));
    assert!(
        source.contains("fn install_folder(") && source.contains("fn install_repo("),
        "the install half is no longer where this guard reads"
    );
    for line in source.lines() {
        let code = line.split("//").next().unwrap_or_default();
        if let Some(read) = READS.iter().find(|read| code.contains(**read)) {
            panic!(
                "the install half reads the disk (`{read}`): {}",
                line.trim()
            );
        }
    }
}
