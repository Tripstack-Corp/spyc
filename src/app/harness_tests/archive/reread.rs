//! Where the columns are while an archive is read again after its write, and
//! once it is (#2596): each stays in the folder it was in.

use super::*;
use crate::app::state::Side;

const ARCHIVES: &[&str] = &["pkg.zip", "pkg.tar.gz"];

/// The archive `name` with a change to `README.md`, the column in its folder
/// `src` on `main.rs`. `check` gets the project's folder and the archive.
fn in_src(name: &str, check: impl FnOnce(&mut App, &Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let dir = std::fs::canonicalize(tmp.path()).unwrap().join("project");
        std::fs::create_dir(&dir).unwrap();
        let archive = dir.join(name);
        if name == "pkg.zip" {
            build_zip(&archive);
        } else {
            build_tar_gz(&archive);
        }
        let mut app = App::test_app(dir.clone());
        app.state.active_project_mut().home = Some(dir.clone());
        let fx = app.request_mount(&archive, false);
        settle(&mut app, fx);
        app.state.chdir(&archive.join("src")).unwrap();
        app.state.focus_on_path(&archive.join("src/main.rs"));
        app.state
            .mounts
            .get_mut(&archive)
            .unwrap()
            .journal
            .rename("README.md", "READ.md");
        check(&mut app, &dir, &archive);
    });
}

/// Write the archive, and stop before it is read again: that is what this
/// returns.
fn written(app: &mut App) -> Vec<Effect> {
    let write = app.cmd_archive("write");
    let landed = write.into_iter().find_map(|e| match e {
        Effect::Archive(op) => Some(run_archive_op(op)),
        _ => None,
    });
    app.file_archive_outcome(landed.expect("a write"));
    let (_, again) = app.apply_archive_outcomes();
    assert!(app.state.mounts.is_empty(), "premise: it is read again");
    again
}

fn at_cursor(app: &App) -> PathBuf {
    let col = app.state.cur();
    col.rows[col.cursor.index].path.clone()
}

/// A watcher's refresh comes in the middle of the read.
#[test]
fn a_refresh_while_an_archive_is_read_again_leaves_the_column_in_its_folder() {
    for name in ARCHIVES {
        in_src(name, |app, _, archive| {
            let again = written(app);
            app.state.refresh_listing();
            let dir = &app.state.cur().listing.dir;
            assert_eq!(*dir, archive.join("src"), "{name}: as it is read");
            settle(app, again);
            let dir = &app.state.cur().listing.dir;
            assert_eq!(*dir, archive.join("src"), "{name}: once it is read");
            assert_eq!(at_cursor(app), archive.join("src/main.rs"), "{name}");
        });
    }
}

#[test]
fn an_archive_read_again_leaves_the_column_in_its_folder() {
    for name in ARCHIVES {
        in_src(name, |app, _, archive| {
            let again = written(app);
            settle(app, again);
            assert_eq!(app.state.cur().listing.dir, archive.join("src"), "{name}");
            assert_eq!(at_cursor(app), archive.join("src/main.rs"), "{name}");
        });
    }
}

/// The user went to another folder meanwhile, and stays there.
#[test]
fn an_archive_read_again_brings_no_column_back_to_it() {
    in_src("pkg.zip", |app, project, _| {
        let again = written(app);
        app.state.chdir(project).unwrap();
        settle(app, again);
        assert_eq!(app.state.cur().listing.dir, project);
    });
}

/// The write removed the folder the column was in.
#[test]
fn a_column_in_a_folder_the_write_removed_goes_to_the_one_above() {
    in_src("pkg.zip", |app, _, archive| {
        let mount = app.state.mounts.get_mut(archive).unwrap();
        mount.journal.delete("src");
        let again = written(app);
        app.state.refresh_listing();
        settle(app, again);
        assert_eq!(app.state.cur().listing.dir, archive);
        assert_eq!(at_cursor(app), archive.join("READ.md"));
    });
}

/// Each column has a folder of its own in the archive.
#[test]
fn both_columns_stay_in_their_folders_of_an_archive_read_again() {
    in_src("pkg.zip", |app, project, archive| {
        let _cwd = CwdGuard;
        app.open_second_commander_at(project);
        app.state.chdir_side(Side::Right, archive).unwrap();
        let again = written(app);
        app.state.refresh_listing();
        settle(app, again);
        assert_eq!(app.state.col(Side::Left).listing.dir, archive.join("src"));
        assert_eq!(app.state.col(Side::Right).listing.dir, archive);
    });
}

/// The archive can't be read again: a column in it is stranded no longer than
/// before.
#[test]
fn a_column_in_an_archive_that_couldnt_be_read_again_goes_home() {
    in_src("pkg.zip", |app, project, archive| {
        let again = written(app);
        std::fs::write(archive, "no archive\n").unwrap();
        settle(app, again);
        app.state.refresh_listing();
        app.land_open_folders();
        assert_eq!(app.state.cur().listing.dir, project);
    });
}

/// A mounted archive opens at once, so an agent that opens one in `b` is
/// answered at once, whatever folder another opens in the other column.
#[test]
fn an_agent_that_opens_an_archive_doesnt_wait_for_the_other_column() {
    use crate::app::state::folder::{Seek, Want};
    in_src("pkg.zip", |app, dir, archive| {
        let slow = crate::fs::read_watch::ReadWatch::holding(dir);
        // The user's own would have the agent refused.
        let mut want = Want::new(dir.to_path_buf(), Seek::Folder, "chdir");
        want.agents = true;
        app.open_folder(want);
        slow.until_held();
        let (reply, answer) = std::sync::mpsc::channel();
        let path = archive.join("src").display().to_string();
        app.serve_mcp(crate::mcp_cmd::McpCommand::OpenWorktree { path }, reply);
        let answer = answer.try_recv();
        assert!(
            matches!(answer, Ok(crate::mcp_cmd::McpResponse::Ok { .. })),
            "{answer:?}"
        );
        assert_eq!(app.state.col(Side::Right).listing.dir, archive.join("src"));
    });
}

/// The `b` that a slow folder is opened over is still in its archive, which
/// can't be unmounted from under it.
#[test]
fn an_archive_a_covered_b_is_in_stays_mounted() {
    in_src("pkg.zip", |app, dir, archive| {
        let src = archive.join("src");
        app.state.chdir(dir).unwrap();
        app.open_second_commander_at(&src);
        assert_eq!(app.state.col(Side::Right).listing.dir, src, "premise");
        let slow = crate::fs::read_watch::ReadWatch::holding(dir);
        app.state.active_project_mut().home = Some(dir.to_path_buf());
        app.open_second_commander();
        slow.until_held();
        app.unmount_archive(archive);
        assert!(app.state.mounts.get(archive).is_some());
    });
}
