//! #1308: a save keeps what each column shows in its directory (the file
//! under its cursor, its picks and its `=` filter), and a restore, which a
//! handover is, puts them back.

use super::*;
use crate::app::state::Side;

/// `dir` with files to pick, and `right/` inside it for column `b`.
fn tree(dir: &std::path::Path) -> std::path::PathBuf {
    for name in ["a.txt", "b.txt", "c.md", "d.txt"] {
        std::fs::write(dir.join(name), name).unwrap();
    }
    let right = dir.join("right");
    std::fs::create_dir(&right).unwrap();
    for name in ["x.txt", "y.txt"] {
        std::fs::write(right.join(name), name).unwrap();
    }
    right
}

fn cursor_on(app: &mut App, side: Side, name: &str) {
    let col = app.state.col_mut(side);
    let at = col
        .rows
        .iter()
        .position(|r| r.path.file_name().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("{name} isn't listed"));
    col.cursor.index = at;
}

fn under_cursor(app: &App, side: Side) -> String {
    let col = app.state.col(side);
    col.rows[col.cursor.index]
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn picked(app: &App, side: Side) -> Vec<String> {
    let mut names: Vec<String> = app
        .state
        .col(side)
        .picks
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Column `a` with b.txt and d.txt picked, the `*.txt` filter and the cursor
/// on d.txt; column `b` in `right/` with y.txt picked and the cursor on it.
fn arranged(dir: &std::path::Path, right: &std::path::Path) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    app.state.chdir_side(Side::Left, dir).unwrap();
    for name in ["b.txt", "d.txt"] {
        app.state.col_mut(Side::Left).picks.insert(&dir.join(name));
    }
    app.state.col_mut(Side::Left).temp_filter = Some("*.txt".into());
    app.state.rebuild_rows_for(Side::Left);
    cursor_on(&mut app, Side::Left, "d.txt");
    app.open_second_commander_at(right);
    app.state
        .col_mut(Side::Right)
        .picks
        .insert(&right.join("y.txt"));
    app.state.rebuild_rows_for(Side::Right);
    cursor_on(&mut app, Side::Right, "y.txt");
    app
}

#[test]
fn a_restore_puts_back_each_columns_cursor_picks_and_filter() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let right = tree(&dir);
        let saved = arranged(&dir, &right).build_manifest();

        let mut app = App::test_app(dir);
        let _effects = app.restore_session(&saved);
        app.land_open_folders();
        assert_eq!(picked(&app, Side::Left), ["b.txt", "d.txt"]);
        assert_eq!(
            app.state.col(Side::Left).temp_filter.as_deref(),
            Some("*.txt")
        );
        assert_eq!(under_cursor(&app, Side::Left), "d.txt");
        let shown: Vec<_> = app
            .state
            .col(Side::Left)
            .rows
            .iter()
            .map(|r| r.display.clone())
            .collect();
        assert!(
            !shown.iter().any(|d| d.contains("c.md")),
            "the filter wasn't applied: {shown:?}"
        );
        assert_eq!(picked(&app, Side::Right), ["y.txt"]);
        assert_eq!(under_cursor(&app, Side::Right), "y.txt");
    });
}

/// A file picked, or under the cursor, that has gone by the restore is left
/// out; the rest comes back.
#[test]
fn a_file_gone_by_the_restore_is_neither_picked_nor_under_the_cursor() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let right = tree(&dir);
        let saved = arranged(&dir, &right).build_manifest();
        std::fs::remove_file(dir.join("d.txt")).unwrap();

        let mut app = App::test_app(dir);
        let _effects = app.restore_session(&saved);
        app.land_open_folders();
        assert_eq!(picked(&app, Side::Left), ["b.txt"]);
        assert_eq!(app.state.col(Side::Left).cursor.index, 0);
        assert_eq!(
            app.state.col(Side::Left).temp_filter.as_deref(),
            Some("*.txt")
        );
    });
}

/// A column that lands somewhere other than where it was saved takes none of
/// what it showed there.
#[test]
fn a_column_restored_elsewhere_keeps_none_of_it() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let right = tree(&dir);
        let mut saved = arranged(&dir, &right).build_manifest();
        saved.projects[0].left_cwd = Some(dir.join("gone"));

        let mut app = App::test_app(dir);
        let _effects = app.restore_session(&saved);
        app.land_open_folders();
        assert!(app.state.col(Side::Left).picks.is_empty());
        assert_eq!(app.state.col(Side::Left).temp_filter, None);
    });
}

/// Picks and the filter dirty the autosave; the cursor, which moves with
/// every key, doesn't.
#[test]
fn picks_and_the_filter_change_the_session_fingerprint_and_the_cursor_doesnt() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let right = tree(&dir);
        let mut app = arranged(&dir, &right);
        let before = app.session_fingerprint();
        cursor_on(&mut app, Side::Left, "b.txt");
        assert_eq!(app.session_fingerprint(), before, "a cursor move");
        app.state
            .col_mut(Side::Left)
            .picks
            .insert(&dir.join("a.txt"));
        let picked = app.session_fingerprint();
        assert_ne!(picked, before, "a pick");
        app.state.col_mut(Side::Right).temp_filter = Some("x*".into());
        assert_ne!(app.session_fingerprint(), picked, "column b's filter");
    });
}

/// A project restored beside the one in view, as `:attach project`, `Space j`
/// and a session's other projects are, gets its column back too.
#[test]
fn a_project_restored_out_of_view_gets_its_column_back() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let base = std::fs::canonicalize(tmp.path()).unwrap();
        let (dir, elsewhere) = (base.join("proj"), base.join("elsewhere"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let right = tree(&dir);
        let saved = arranged(&dir, &right).build_manifest();

        let mut app = App::test_app(elsewhere);
        let held = crate::state::sessions::Held::by_running(&[]);
        let opened = app
            .restore_handed_over(&saved.projects[0], &held)
            .expect("the project opens");
        let (picks, filter) = app.as_project(opened.id, |app| {
            (
                picked(app, Side::Left),
                app.state.col(Side::Left).temp_filter.clone(),
            )
        });
        assert_eq!(picks, ["b.txt", "d.txt"]);
        assert_eq!(filter.as_deref(), Some("*.txt"));
    });
}

/// `dir` as a repository with `tree`'s files committed, and `right/w.txt`
/// committed too.
fn repository(dir: &std::path::Path) -> std::path::PathBuf {
    let right = tree(dir);
    std::fs::write(right.join("w.txt"), "w").unwrap();
    crate::git::test_support::run_git(dir, &["init"]);
    crate::git::test_support::run_git(dir, &["add", "."]);
    crate::git::test_support::run_git(dir, &["commit", "-m", "c1"]);
    right
}

/// Column `side`'s git walk, landed as the off-thread worker lands one.
fn land_walk(app: &mut App, side: Side) {
    use crate::app::state::GitWorkerResult;
    let root = app
        .state
        .col(side)
        .git_cache
        .current_repo_root
        .clone()
        .expect("the column is in the repository");
    let (entries, index_mtime, head_mtime) = crate::git::status::repo_status_stable(&root);
    let generation = app.state.col(side).git_cache.git_generation;
    let project = app.state.active;
    app.apply_git_worker_result(GitWorkerResult {
        generation,
        repo_root: root,
        project,
        side,
        entries,
        index_mtime,
        head_mtime,
        excludes: crate::git::excludes::Stamp::default(),
    });
}

/// #1436: column `b` under `=git` lists nothing until its first git walk
/// lands off the loop, so its saved file can't be found at the restore; once
/// the walk lands, the cursor is on it, not on the first changed file.
#[test]
fn a_restored_cursor_finds_its_file_once_the_git_walk_lands() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&dir).unwrap();
        let right = repository(&dir);
        for name in ["x.txt", "y.txt"] {
            std::fs::write(right.join(name), "changed").unwrap();
        }
        let mut before = App::test_app(dir.clone());
        before.open_second_commander_at(&right);
        before.state.col_mut(Side::Right).temp_filter = Some("git".into());
        before.state.rebuild_rows_for(Side::Right);
        cursor_on(&mut before, Side::Right, "y.txt");
        let saved = before.build_manifest();

        let mut app = App::test_app(dir);
        app.wire_git_worker();
        let _effects = app.restore_session(&saved);
        app.land_open_folders();
        assert!(
            app.state.col(Side::Right).rows.is_empty(),
            "premise: under `=git`, column b lists nothing before its walk"
        );
        land_walk(&mut app, Side::Right);
        assert_eq!(under_cursor(&app, Side::Right), "y.txt");
    });
}

/// #1436: a rebuild that lists a row above the restored cursor's file, as a
/// git walk landing with a deleted file's row does, leaves the cursor on its
/// file.
#[test]
fn a_rebuild_never_moves_a_restored_cursor_off_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap().join("repo");
        std::fs::create_dir(&dir).unwrap();
        let right = repository(&dir);
        std::fs::remove_file(right.join("w.txt")).unwrap();
        let mut before = App::test_app(dir.clone());
        before.open_second_commander_at(&right);
        cursor_on(&mut before, Side::Right, "y.txt");
        let saved = before.build_manifest();

        let mut app = App::test_app(dir);
        app.wire_git_worker();
        let _effects = app.restore_session(&saved);
        app.land_open_folders();
        assert_eq!(
            under_cursor(&app, Side::Right),
            "y.txt",
            "premise: the restore put the cursor on its file"
        );
        land_walk(&mut app, Side::Right);
        assert!(
            app.state.col(Side::Right).rows.iter().any(|r| r.deleted),
            "premise: the walk listed the deleted file's row"
        );
        assert_eq!(under_cursor(&app, Side::Right), "y.txt");
    });
}

/// Each column takes back what it showed when the path it was saved at leads
/// to where it lands, written however the session file writes it: column `a`
/// and column `b` decide alike (#1448).
#[test]
fn both_columns_know_their_place_however_its_path_is_written() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap();
        let right = tree(&dir);
        let mut saved = arranged(&dir, &right).build_manifest();
        std::os::unix::fs::symlink(&dir, dir.join("here")).unwrap();
        std::os::unix::fs::symlink(&right, dir.join("there")).unwrap();
        saved.projects[0].left_cwd = Some(dir.join("here"));
        let split = saved.projects[0].vsplit.as_mut().expect("column b is open");
        split.right_cwd = Some(dir.join("there"));

        let mut app = App::test_app(dir);
        let _effects = app.restore_session(&saved);
        app.land_open_folders();
        assert_eq!(picked(&app, Side::Left), ["b.txt", "d.txt"], "column a");
        assert_eq!(picked(&app, Side::Right), ["y.txt"], "column b");
    });
}

/// #1720: a pick whose path isn't UTF-8 is saved, its bytes kept, and put
/// back while it is listed: no pick is left out of the session.
#[test]
fn a_pick_whose_path_isnt_utf8_is_saved_with_its_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(tmp.path()).unwrap();
    let mut app = App::test_app(dir.clone());
    app.state.chdir_side(Side::Left, &dir).unwrap();
    let odd = dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));
    app.state.col_mut(Side::Left).picks.insert(&odd);
    let (mut saved, picks) = app
        .state
        .draft_column(Side::Left)
        .expect("a column to keep");
    saved.picks = picks.sorted();
    assert_eq!(saved.picks, std::slice::from_ref(&odd));
    let json = serde_json::to_string(&saved).expect("it saves");
    let back: crate::state::sessions::SavedColumn = serde_json::from_str(&json).expect("and loads");
    assert_eq!(back.picks, [odd]);
}
