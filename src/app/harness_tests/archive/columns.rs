//! Two columns and one archive: a change made in the column with the keyboard,
//! and the end of one, show in the other column too.

use super::*;
use crate::app::state::Side;

/// `a` lists `work/`, which holds `pkg.zip`; `b` is inside the archive and has
/// the keyboard. No watch is on the staging folder.
struct Beside {
    app: App,
    dir: PathBuf,
    archive: PathBuf,
}

fn beside(test: impl FnOnce(&mut Beside)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let _cwd = CwdGuard;
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let dir = root.join("work");
        std::fs::create_dir(&dir).unwrap();
        let archive = dir.join("pkg.zip");
        build_zip(&archive);
        let mut app = App::test_app(dir.clone());
        app.state.refresh_listing();
        app.open_second_commander_at(&dir);
        mount_inline(&mut app, &archive, &root.join("staging"));
        assert_eq!(app.state.focused_side(), Side::Right, "premise");
        assert_eq!(app.state.cur().listing.dir, archive, "premise");
        assert!(!marked_in_a(&mut app), "premise: nothing is pending");
        test(&mut Beside { app, dir, archive });
    });
}

/// Whether column `a`, as drawn, marks `pkg.zip` as holding unwritten changes.
fn marked_in_a(app: &mut App) -> bool {
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 14)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer().clone();
    // The first line is the top bar, which names directories.
    let row = (1..buf.area.height)
        .map(|y| (0..70).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .find(|line| line.contains("pkg.zip"))
        .expect("column a draws the archive");
    row.contains('~')
}

/// Edit `README.md` from `b`, and have the save noticed.
fn edit_in_b(app: &mut App, archive: &Path) {
    app.state.focus_on_path(&archive.join("README.md"));
    let fx = app.apply(&Action::EnterOrEdit).unwrap();
    settle(app, fx);
    let mount = app.state.mounts.get(archive).expect("mounted");
    let staged = mount.staging_path(mount.index.get("README.md").unwrap());
    std::fs::write(staged, b"# edited by hand\n").unwrap();
    assert!(app.settle_archive_edits(), "the edit is noticed");
    assert!(marked_in_a(app), "premise: a marks the archive");
}

/// Send `a` into the archive, the keyboard staying in `b`.
fn send_a_inside(app: &mut App, archive: &Path) {
    app.state.chdir_side(Side::Left, archive).unwrap();
    assert_eq!(app.state.focused_side(), Side::Right, "premise");
}

fn listed_in_a(app: &App) -> Vec<&str> {
    let rows = &app.state.col(Side::Left).rows;
    rows.iter().map(|r| r.display.as_str()).collect()
}

/// Copy `name`, a real file beside the archive, into the archive.
fn copy_in(app: &mut App, dir: &Path, archive: &Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).unwrap();
    settle(
        app,
        vec![Effect::FileOp(crate::app::file_ops::FileOp::Copy {
            paths: vec![dir.join(name)],
            dest: archive.to_path_buf(),
        })],
    );
}

// ── the end of a pending change ───────────────────────────────────────────

#[test]
fn a_discard_clears_the_mark_in_the_other_column() {
    beside(|t| {
        edit_in_b(&mut t.app, &t.archive);
        let fx = t.app.cmd_archive("discard");
        settle(&mut t.app, fx);
        assert!(!t.app.mount_is_dirty(&t.archive), "premise: discarded");
        assert!(!marked_in_a(&mut t.app), "a still marks the archive");
    });
}

#[test]
fn a_write_clears_the_mark_in_the_other_column() {
    beside(|t| {
        edit_in_b(&mut t.app, &t.archive);
        let fx = t.app.cmd_archive("write");
        settle(&mut t.app, fx);
        assert!(!t.app.mount_is_dirty(&t.archive), "premise: written");
        assert!(!marked_in_a(&mut t.app), "a still marks the archive");
    });
}

/// `:archive unmount`, its offer to write answered with `n`.
#[test]
fn an_unmount_that_drops_the_changes_clears_the_mark_in_the_other_column() {
    beside(|t| {
        edit_in_b(&mut t.app, &t.archive);
        let fx = t.app.cmd_archive("unmount");
        assert!(fx.is_empty(), "it asks first: {fx:?}");
        let fx = t.app.handle_key(key('n')).unwrap();
        settle(&mut t.app, fx);
        assert!(t.app.state.mounts.is_empty(), "premise: unmounted");
        assert!(!marked_in_a(&mut t.app), "a still marks the archive");
    });
}

// ── a change made inside spyc ─────────────────────────────────────────────

#[test]
fn a_member_removed_in_one_column_marks_the_archive_in_the_other() {
    beside(|t| {
        let inner = t.archive.join("README.md");
        t.app.state.focus_on_path(&inner);
        let fx = t.app.apply(&Action::RemovePrompt(None)).unwrap();
        assert!(fx.is_empty(), "it asks first: {fx:?}");
        let fx = t.app.handle_key(key('y')).unwrap();
        settle(&mut t.app, fx);
        assert!(t.app.mount_is_dirty(&t.archive), "premise: pending");
        assert!(marked_in_a(&mut t.app), "a doesn't mark the archive");
    });
}

/// Both columns inside the archive: what is brought in from one is listed in
/// the other with its size, and a discard takes it out of both. The other
/// column's cursor stays on its file, though rows come and go above it.
#[test]
fn a_column_inside_the_archive_follows_the_other_ones_changes() {
    beside(|t| {
        let (app, archive) = (&mut t.app, &t.archive);
        send_a_inside(app, archive);
        assert_eq!(listed_in_a(app), ["src/", "README.md"], "premise");
        app.state.col_mut(Side::Left).cursor.index = 1;
        let at = |app: &App| {
            let col = app.state.col(Side::Left);
            col.rows[col.cursor.index].display.clone()
        };

        copy_in(app, &t.dir, archive, "AAA.txt", "brought in\n");

        assert_eq!(listed_in_a(app), ["src/", "AAA.txt", "README.md"]);
        assert_eq!(at(app), "README.md");
        let entries = &app.state.col(Side::Left).listing.entries;
        let added = entries.iter().find(|e| e.name == "AAA.txt").unwrap();
        assert_eq!(
            added.size, 11,
            "a lists it as it was before its copy landed"
        );

        let fx = app.cmd_archive("discard");
        settle(app, fx);

        assert_eq!(listed_in_a(app), ["src/", "README.md"]);
        assert_eq!(at(app), "README.md");
    });
}

/// The same size, for a file put there from the inventory.
#[test]
fn a_put_into_the_archive_shows_its_size_in_the_other_column() {
    use crate::app::inventory_ops::{InventoryOp, YankSource};
    beside(|t| {
        let (app, archive) = (&mut t.app, &t.archive);
        send_a_inside(app, archive);
        let source = t.dir.join("AAA.txt");
        std::fs::write(&source, "brought in\n").unwrap();
        let sources = vec![YankSource::plain(source)];
        settle(app, vec![Effect::Inventory(InventoryOp::Yank { sources })]);
        let ids = app.state.inventory.items().map(|i| i.id.clone()).collect();
        let dest_dir = archive.clone();
        settle(
            app,
            vec![Effect::Inventory(InventoryOp::put(dest_dir, ids))],
        );

        let entries = &app.state.col(Side::Left).listing.entries;
        let added = entries.iter().find(|e| e.name == "AAA.txt");
        assert_eq!(added.map(|e| e.size), Some(11));
    });
}

/// Column `a`, in a folder of the archive and sorted its own way, lists that
/// folder in that order after a change made there from `b`.
#[test]
fn a_column_in_a_folder_of_the_archive_keeps_its_folder_and_its_sort() {
    beside(|t| {
        let (app, src) = (&mut t.app, t.archive.join("src"));
        send_a_inside(app, &src);
        app.state.col_mut(Side::Left).sort_reversed = true;
        assert_eq!(listed_in_a(app), ["deep/", "main.rs"], "premise");

        copy_in(app, &t.dir, &src, "aaa.rs", "// brought in\n");

        assert_eq!(app.state.col(Side::Left).listing.dir, src);
        assert_eq!(listed_in_a(app), ["deep/", "main.rs", "aaa.rs"]);
    });
}

/// The other way round: a change made from column `a`, which has the
/// keyboard, shows in `b`, inside the archive.
#[test]
fn a_change_made_from_a_shows_in_b_inside_the_archive() {
    beside(|t| {
        let (app, archive) = (&mut t.app, &t.archive);
        app.apply(&Action::VsplitFocusLeft).unwrap();
        assert_eq!(app.state.focused_side(), Side::Left, "premise");

        copy_in(app, &t.dir, archive, "AAA.txt", "brought in\n");

        let rows = &app.state.col(Side::Right).rows;
        let listed: Vec<&str> = rows.iter().map(|r| r.display.as_str()).collect();
        assert_eq!(listed, ["src/", "AAA.txt", "README.md"]);
    });
}

/// The mounts are every project's: a file copied into the archive from one the
/// user has left marks the archive in the project they are in.
#[test]
fn a_copy_from_another_project_marks_the_archive_in_the_one_in_view() {
    beside(|t| {
        let x = t.app.state.active;
        let y = t.app.add_test_project(&t.dir);
        t.app.switch_project(y);
        assert!(!marked_in_a(&mut t.app), "premise");
        t.app.as_project(x, |app| {
            copy_in(app, &t.dir, &t.archive, "AAA.txt", "brought in\n");
        });
        assert!(t.app.mount_is_dirty(&t.archive), "premise: pending");
        assert!(marked_in_a(&mut t.app), "the archive isn't marked");
    });
}

/// A member asked about is marked in both columns, and in neither once answered.
#[test]
fn a_member_asked_about_is_marked_until_the_answer() {
    beside(|t| {
        let (app, archive) = (&mut t.app, &t.archive);
        send_a_inside(app, archive);
        app.state.focus_on_path(&archive.join("README.md"));
        let marked = |app: &mut App| {
            app.view.term_size = (100, 24);
            let warning = app.view.theme.delete_warning;
            let frame = super::super::clicks::drawn(app);
            let row = (0..24).filter(|y| (0..100).any(|x| frame[(x, *y)].bg == warning));
            let row = row.map(|y| (0..100).map(|x| frame[(x, y)].symbol()).collect::<String>());
            row.map(|line| line.matches("README.md").count())
                .sum::<usize>()
        };
        assert_eq!(marked(app), 0);
        app.apply(&Action::RemovePrompt(None)).unwrap();
        assert_eq!(marked(app), 2);
        app.handle_key(key('n')).unwrap();
        assert_eq!(marked(app), 0);
    });
}
