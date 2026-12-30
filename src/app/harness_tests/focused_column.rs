//! Actions taken in column `b` act on `b`. Each of these read or wrote
//! `state.left` — column `a` — while the keyboard was in `b`.

use super::*;
use crate::app::View;
use crate::app::graveyard_ops::GraveyardOutcome;
use crate::state::graveyard::Graveyard;

/// Press `p` or `P` in a graveyard and run its restore to its end, as a worker
/// would, here.
fn restore_by(app: &mut App, c: char) {
    for effect in app.handle_key(key(c)).unwrap() {
        if let Effect::Graveyard(op) = effect {
            let outcome = crate::app::graveyard_ops::run_graveyard_op(op);
            app.file_graveyard_outcome(outcome);
        }
    }
    app.apply_graveyard_outcomes();
}

/// Columns `a` and `b` holding the named files, `b` open and focused.
fn two_columns(
    tmp: &std::path::Path,
    a_files: &[&str],
    b_files: &[&str],
) -> (App, std::path::PathBuf, std::path::PathBuf) {
    let root = std::fs::canonicalize(tmp).unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    for (dir, files) in [(&a, a_files), (&b, b_files)] {
        std::fs::create_dir(dir).unwrap();
        for name in files {
            std::fs::write(dir.join(name), name).unwrap();
        }
    }
    let mut app = App::test_app(a.clone());
    app.state.refresh_listing(); // `test_app` doesn't list its dir
    app.open_second_commander_at(&b);
    assert_eq!(app.focused_side(), state::Side::Right);
    (app, a, b)
}

fn b_col(app: &App) -> &state::Commander {
    app.state
        .active_project()
        .right
        .as_ref()
        .expect("b is open")
}

fn bury(tmp: &std::path::Path, names: &[&str]) {
    let buried = tmp.join("buried");
    std::fs::create_dir_all(&buried).unwrap();
    for name in names {
        let p = buried.join(name);
        std::fs::write(&p, name).unwrap();
        Graveyard::write_entry(&p).unwrap();
    }
}

/// The graveyard opened in `b` navigates `b`'s cursor over `b`'s rows, and
/// `p` restores the entry under THAT cursor. Moving by `a`'s row count froze
/// `j` whenever `a` was shorter, and restore/purge indexed the graveyard
/// with `a`'s cursor — a purge of whichever entry `a`'s file row lined up with.
#[test]
fn the_graveyard_in_column_b_moves_and_restores_bs_cursor_entry() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, b) = two_columns(tmp.path(), &[], &[]);
        bury(tmp.path(), &["one.txt", "two.txt", "three.txt"]);
        app.state.active_project_mut().left.grid_dims.rows_per_col = 20;
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .grid_dims
            .rows_per_col = 20;
        app.state.open_graveyard_view();
        assert!(matches!(b_col(&app).view, View::Graveyard));
        assert_eq!(b_col(&app).rows.len(), 3);

        app.handle_key(key('j')).unwrap();
        assert_eq!(b_col(&app).cursor.index, 1, "j moves b over b's own rows");
        app.handle_key(key('G')).unwrap();
        assert_eq!(b_col(&app).cursor.index, 2, "G lands on b's last row");
        assert_eq!(
            app.state.active_project().left.cursor.index,
            0,
            "a's cursor never moved"
        );

        let under_cursor = app.state.graveyard[2].filename.clone();
        restore_by(&mut app, 'p');
        assert!(
            b.join(&under_cursor).exists(),
            "p restored the entry under b's cursor ({under_cursor}) into b; flash: {:?}",
            app.flash_text()
        );
    });
}

/// An undo that lands while `b` shows the graveyard refreshes `b`'s view.
/// The refresh ran only when `a` showed the graveyard.
#[test]
fn an_undo_landing_refreshes_the_graveyard_open_in_column_b() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, b) = two_columns(tmp.path(), &[], &[]);
        bury(tmp.path(), &["x", "y", "z"]);
        app.state.open_graveyard_view();
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .cursor
            .index = 2;

        // The undo worker restored one entry and deleted it from the graveyard.
        let restored = app.state.graveyard[2].clone();
        Graveyard::delete_entry(&restored);
        app.file_graveyard_outcome(GraveyardOutcome::Restored {
            filename: restored.filename,
            dest: b,
            by: crate::app::graveyard_ops::RestoredBy::Undo,
            result: Ok(()),
        });
        app.apply_graveyard_outcomes();

        assert_eq!(
            b_col(&app).rows.len(),
            2,
            "b's view dropped the restored entry"
        );
        assert_eq!(
            b_col(&app).cursor.index,
            1,
            "and b's cursor was clamped into it"
        );
    });
}

/// A graveyard change landing off-thread leaves a column showing a directory
/// alone. It clamped `a`'s cursor to the graveyard's length whatever `a`
/// showed, so a cascade landing after launch snapped `a`'s cursor upward.
#[test]
fn a_landed_graveyard_change_leaves_a_directory_cursor_alone() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, _b) = two_columns(tmp.path(), &["1", "2", "3", "4"], &[]);
        bury(tmp.path(), &["x"]);
        assert_eq!(app.state.active_project().left.rows.len(), 4);
        app.state.active_project_mut().left.cursor.index = 3;

        app.file_graveyard_outcome(GraveyardOutcome::Cascaded {
            trashed: 1,
            errors: 0,
        });
        app.apply_graveyard_outcomes();

        assert_eq!(
            app.state.active_project().left.cursor.index,
            3,
            "a lists a directory"
        );
    });
}

/// Confirming `R` in `b` clears `b`'s picks — the ones just removed — and
/// leaves `a`'s alone. It cleared `a`'s, so an unrelated selection in the
/// other column vanished and `b` kept picks naming deleted files.
#[test]
fn confirming_a_remove_in_column_b_clears_bs_picks_not_as() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, b) = two_columns(tmp.path(), &["keep.txt"], &["gone.txt"]);
        let (in_a, in_b) = (a.join("keep.txt"), b.join("gone.txt"));
        app.state.active_project_mut().left.picks.insert(&in_a);
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .picks
            .insert(&in_b);

        app.apply(&Action::RemovePrompt(None)).unwrap();
        assert_eq!(
            app.state.pending_delete_preview.as_deref(),
            Some(&[in_b][..]),
            "the prompt targets b's picks"
        );
        app.handle_key(key('y')).unwrap();

        assert!(
            b_col(&app).picks.is_empty(),
            "b's removed picks are cleared"
        );
        assert!(
            app.state
                .active_project()
                .left
                .picks
                .iter()
                .any(|p| p == &in_a),
            "a's picks survive a remove in b"
        );
    });
}

/// Tab in a `/` search typed in `b` turns the term into `b`'s filter. It set
/// `a`'s, then rebuilt `b`'s rows — so the filter appeared nowhere visible
/// and silently narrowed the other column.
#[test]
fn tab_in_a_search_in_column_b_filters_b() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, _b) = two_columns(tmp.path(), &[], &[]);
        app.apply(&Action::SearchPrompt).unwrap();
        app.handle_key(key('f')).unwrap();
        app.handle_key(key('o')).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::empty()))
            .unwrap();

        assert_eq!(b_col(&app).temp_filter.as_deref(), Some("fo*"));
        assert_eq!(
            app.state.active_project().left.temp_filter,
            None,
            "a is not filtered"
        );
    });
}

/// Reloading the config re-applies `[[ignore_masks]]` to every open column,
/// and each column redraws without what its masks now hide. Only `a` was
/// reset, so `b` kept the masks it was opened with until it closed.
#[test]
fn a_config_reload_updates_the_masks_of_both_columns() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, _b) = two_columns(tmp.path(), &[], &["x.zzmask", "kept"]);
        assert_eq!(b_col(&app).rows.len(), 2);
        std::fs::write(
            a.join(".spycrc.toml"),
            "[[ignore_masks]]\ngroup = 2\npatterns = [\"*.zzmask\"]\nenabled = true\n",
        )
        .unwrap();

        app.reload_config();

        assert!(
            app.state.active_project().left.masks.hides("x.zzmask"),
            "a picked up the new mask; flash: {:?}",
            app.flash_text()
        );
        assert!(b_col(&app).masks.hides("x.zzmask"), "so did b");
        let shown: Vec<&str> = b_col(&app)
            .rows
            .iter()
            .map(|r| r.display.as_str())
            .collect();
        assert_eq!(shown, ["kept"], "b redrew without the masked file");
    });
}

/// With no PROJECT_HOME the terminal title names the focused column's
/// directory, as the status bar does. It named `a`'s.
#[test]
fn the_terminal_title_falls_back_to_the_focused_columns_dir() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, _b) = two_columns(tmp.path(), &[], &[]);
        app.state.active_project_mut().home = None;
        app.state.session_name = None;

        assert!(app.term_title_effect().is_some());

        let title = app.view.last_term_title.as_deref().expect("title composed");
        assert!(title.ends_with(": b"), "{title}");
    });
}

/// Session info reports the focused column throughout. It printed `b`'s cwd
/// beside `a`'s entry, visible and pick counts.
#[test]
fn session_info_counts_the_column_it_names() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, b) = two_columns(tmp.path(), &[], &["one", "two", "three"]);
        app.state
            .active_project_mut()
            .right
            .as_mut()
            .unwrap()
            .picks
            .insert(&b.join("one"));

        app.show_session_info();

        let pager = app
            .view
            .project()
            .pager
            .as_ref()
            .expect("session info opened");
        let text: Vec<String> = pager
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let field = |name: &str| {
            text.iter()
                .find(|l| l.starts_with(name))
                .unwrap_or_else(|| panic!("no {name} line in {text:?}"))
                .clone()
        };
        assert_eq!(field("entries"), "entries  : 3");
        assert_eq!(field("visible"), "visible  : 3");
        assert_eq!(field("picks"), "picks    : 1");
    });
}

/// Bury `buried/one.txt` once for each text, oldest first, 100 s apart.
fn bury_versions(tmp: &std::path::Path, texts: &[&str]) -> Vec<crate::state::graveyard::Entry> {
    let buried = tmp.join("buried");
    std::fs::create_dir_all(&buried).unwrap();
    let file = buried.join("one.txt");
    let mut entries = Vec::new();
    for (i, text) in texts.iter().enumerate() {
        std::fs::write(&file, text).unwrap();
        let mut entry = Graveyard::write_entry(&file).unwrap();
        entry.timestamp = 100 * (i as u64 + 1);
        let meta = tmp.join("graveyard").join(format!("{}.json", entry.id));
        std::fs::write(meta, serde_json::to_string(&entry).unwrap()).unwrap();
        entries.push(entry);
    }
    std::fs::remove_file(&file).unwrap();
    entries
}

fn keyboard_in(app: &mut App, side: state::Side) {
    let split = app.state.active_project_mut().vsplit.as_mut();
    split.expect("two columns").focus = side;
}

fn put_bs_cursor_on(app: &mut App, row: usize) {
    let b = app.state.active_project_mut().right.as_mut();
    b.expect("two columns").cursor.index = row;
}

/// A copy of `a/new.txt` to `a/copy.txt` lands, the keyboard in `a`.
fn a_copy_lands_in_a(app: &mut App, a: &std::path::Path) {
    use crate::app::file_ops::{FileOp, run_file_op};
    keyboard_in(app, state::Side::Left);
    let origin = app.state.active;
    let outcome = run_file_op(FileOp::Copy {
        paths: vec![a.join("new.txt")],
        dest: a.join("copy.txt"),
    });
    app.runtime.file_results.land((origin, outcome));
    app.apply_file_outcomes();
    assert!(a.join("copy.txt").exists(), "premise: the copy was made");
}

/// Two versions of one file are in the graveyard, and `b`'s cursor is on the
/// older. A copy landing in `a` moved it to the newer, the first row of that
/// path, and `P` restored that one.
#[test]
fn a_copy_in_a_leaves_bs_graveyard_cursor_on_its_version() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, _b) = two_columns(tmp.path(), &["new.txt"], &[]);
        bury_versions(tmp.path(), &["older", "newer"]);
        app.state.open_graveyard_view();
        put_bs_cursor_on(&mut app, 1);

        a_copy_lands_in_a(&mut app, &a);

        assert_eq!(b_col(&app).cursor.index, 1, "b's cursor stays on the older");
        keyboard_in(&mut app, state::Side::Right);
        restore_by(&mut app, 'P');
        let restored = std::fs::read_to_string(tmp.path().join("buried/one.txt")).unwrap();
        assert_eq!(restored, "older");
    });
}

/// An undo from `a` takes the newest version out of the graveyard, a row above
/// the one `b`'s cursor is on. The cursor goes up with its version, not onto
/// the row that took its number.
#[test]
fn an_undo_in_a_leaves_bs_graveyard_cursor_on_its_version() {
    use crate::app::graveyard_ops::{GraveyardOp, run_graveyard_op};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, _b) = two_columns(tmp.path(), &[], &[]);
        let newest = bury_versions(tmp.path(), &["oldest", "middle", "newest"]).remove(2);
        app.state.open_graveyard_view();
        put_bs_cursor_on(&mut app, 1);

        keyboard_in(&mut app, state::Side::Left);
        app.file_graveyard_outcome(run_graveyard_op(GraveyardOp::Restore {
            entry: Box::new(newest),
            dest: a,
            by: crate::app::graveyard_ops::RestoredBy::Undo,
        }));
        app.apply_graveyard_outcomes();

        assert_eq!(b_col(&app).rows.len(), 2, "premise: the undo is shown");
        assert_eq!(b_col(&app).cursor.index, 0, "b's cursor stays on its row");
        keyboard_in(&mut app, state::Side::Right);
        restore_by(&mut app, 'P');
        let restored = std::fs::read_to_string(tmp.path().join("buried/one.txt")).unwrap();
        assert_eq!(restored, "middle");
    });
}

/// Both columns show the graveyard, and `a` restores its newest version, a row
/// above `b`'s cursor. `P` restores the version `b` shows under its cursor.
#[test]
fn a_restore_in_a_leaves_b_restoring_the_version_it_shows() {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, _b) = two_columns(tmp.path(), &[], &[]);
        bury_versions(tmp.path(), &["oldest", "middle", "newest"]);
        app.state.open_graveyard_view();
        put_bs_cursor_on(&mut app, 1);
        keyboard_in(&mut app, state::Side::Left);
        app.state.open_graveyard_view();
        restore_by(&mut app, 'p');
        assert_eq!(
            std::fs::read_to_string(a.join("one.txt")).unwrap(),
            "newest",
            "premise: a restored the newest into its directory"
        );

        keyboard_in(&mut app, state::Side::Right);
        restore_by(&mut app, 'P');
        let restored = std::fs::read_to_string(tmp.path().join("buried/one.txt")).unwrap();
        assert_eq!(restored, "middle");
    });
}

/// Two spycs that each took the same file leave two inventory rows of one
/// path. A copy landing in `a` keeps `b`'s cursor on its own.
#[test]
fn a_copy_in_a_leaves_bs_inventory_cursor_on_its_item() {
    use crate::state::inventory::Inventory;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, _b) = two_columns(tmp.path(), &["new.txt"], &[]);
        for _spyc in 0..2 {
            Inventory::new().yank(&a.join("new.txt")).unwrap();
        }
        app.state.inventory = Inventory::load();
        app.state.toggle_inventory_view();
        assert_eq!(b_col(&app).rows.len(), 2, "premise: two rows of one path");
        put_bs_cursor_on(&mut app, 1);

        a_copy_lands_in_a(&mut app, &a);

        assert_eq!(b_col(&app).cursor.index, 1, "b's cursor stays on its item");
    });
}

/// The id of the entry `b` draws under its cursor.
fn bs_entry(app: &App) -> String {
    let b = b_col(app);
    let row = b.rows.get(b.cursor.index).expect("b has rows");
    row.entry_id.clone().expect("b's rows are entries")
}

/// `b` is restored with its cursor on `one.txt`, and opens the graveyard. A
/// newer version of a `one.txt` landing there took its cursor up with it.
#[test]
fn a_restored_cursor_leaves_bs_graveyard_cursor_on_its_version() {
    use crate::state::sessions::SavedColumn;
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, _a, _b) = two_columns(tmp.path(), &[], &["one.txt"]);
        let saved = SavedColumn {
            cursor: Some("one.txt".into()),
            ..SavedColumn::default()
        };
        app.state.restore_column(state::Side::Right, &saved);
        assert!(b_col(&app).restored_cursor.is_some(), "premise: restored");
        bury_versions(tmp.path(), &["older", "newer"]);
        app.state.open_graveyard_view();
        let was = bs_entry(&app);

        bury(tmp.path(), &["one.txt"]);
        app.file_graveyard_outcome(GraveyardOutcome::Purged {
            trashed: 1,
            underway: 0,
            errors: 0,
            why: None,
        });
        app.apply_graveyard_outcomes();

        assert_eq!(b_col(&app).rows.len(), 3, "premise: the newest is listed");
        assert_eq!(bs_entry(&app), was, "b's cursor stays on its version");
    });
}

/// As `a_restore_in_a_leaves_b_restoring_the_version_it_shows`, for the keys
/// that purge: `x` and `dd` take the version `b` shows under its cursor.
#[test]
fn a_restore_in_a_leaves_b_purging_the_version_it_shows() {
    use crate::app::graveyard_ops::GraveyardOp;
    for keys in ["x", "dd"] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let (mut app, _a, _b) = two_columns(tmp.path(), &[], &[]);
            let all = bury_versions(tmp.path(), &["oldest", "middle", "newest"]);
            app.state.open_graveyard_view();
            put_bs_cursor_on(&mut app, 1);
            keyboard_in(&mut app, state::Side::Left);
            app.state.open_graveyard_view();
            restore_by(&mut app, 'p');

            keyboard_in(&mut app, state::Side::Right);
            let mut effects = Vec::new();
            for k in keys.chars() {
                effects.extend(app.handle_key(key(k)).unwrap());
            }
            let [Effect::Graveyard(GraveyardOp::Purge { entry })] = &effects[..] else {
                panic!("{keys}: {effects:?}, {:?}", app.flash_text());
            };
            assert_eq!(entry.id, all[1].id, "{keys}");
        });
    }
}

/// An item leaves the inventory while another project is in view. Back in the
/// first, whose rows aren't read again yet, `t` and `x` take the item drawn.
#[test]
fn the_inventorys_keys_take_the_item_drawn_after_a_project_switch() {
    use crate::app::inventory_ops::{InventoryOp, run_inventory_op};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let files = ["1.txt", "2.txt", "3.txt"];
        let (mut app, a, _b) = two_columns(tmp.path(), &files, &[]);
        for name in files {
            app.state.inventory.yank(&a.join(name)).unwrap();
        }
        app.state.toggle_inventory_view();
        put_bs_cursor_on(&mut app, 1);
        let shown = bs_entry(&app);

        let first = app.state.active;
        let home = tmp.path().join("other");
        std::fs::create_dir(&home).unwrap();
        let other = app.add_test_project(&home);
        app.make_active(other);
        let gone = app.state.inventory.items().next().unwrap().id.clone();
        app.file_inventory_outcome(run_inventory_op(InventoryOp::Remove {
            id: gone,
            show_flash: false,
        }));
        app.apply_inventory_outcomes();
        app.make_active(first);
        assert_eq!(app.state.inventory.len(), 2, "premise: one has gone");
        assert_eq!(b_col(&app).rows.len(), 3, "premise: b still draws it");

        app.handle_key(key('t')).unwrap();
        assert_eq!(app.state.inventory.selected_ids(), [shown.as_str()]);
        put_bs_cursor_on(&mut app, 1);
        let took = app.handle_key(key('x')).unwrap();
        assert!(
            took.iter().any(|fx| matches!(
                fx,
                Effect::Inventory(InventoryOp::Remove { id, .. }) if *id == shown
            )),
            "x takes another item than the one drawn"
        );
    });
}

/// `b` still shows the graveyard when `a` leaves its own, by `:graveyard`
/// again or for the inventory: `p` there restores the entry it draws.
#[test]
fn leaving_the_graveyard_in_a_leaves_bs_its_entries() {
    for how in ["closed", "inventory"] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let (mut app, _a, b) = two_columns(tmp.path(), &[], &[]);
            bury(tmp.path(), &["x", "y"]);
            app.state.open_graveyard_view();
            keyboard_in(&mut app, state::Side::Left);
            app.state.open_graveyard_view();
            if how == "closed" {
                app.state.open_graveyard_view();
            } else {
                app.state.toggle_inventory_view();
            }

            keyboard_in(&mut app, state::Side::Right);
            app.state.rebuild_rows();
            assert_eq!(b_col(&app).rows.len(), 2, "{how}: b's rows");
            restore_by(&mut app, 'p');
            let restored = ["x", "y"].iter().filter(|n| b.join(n).exists()).count();
            assert_eq!(restored, 1, "{how}: {:?}", app.flash_text());
        });
    }
}

/// A file removed in `a` is listed at once in the graveyard `b` shows.
#[test]
fn a_delete_in_a_is_listed_in_bs_graveyard() {
    use crate::app::graveyard_ops::{GraveyardOp, run_graveyard_op};
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let (mut app, a, _b) = two_columns(tmp.path(), &["gone.txt"], &[]);
        bury(tmp.path(), &["x"]);
        app.state.open_graveyard_view();
        keyboard_in(&mut app, state::Side::Left);
        app.file_graveyard_outcome(run_graveyard_op(GraveyardOp::Archive {
            paths: vec![a.join("gone.txt")],
        }));
        app.apply_graveyard_outcomes();
        assert_eq!(b_col(&app).rows.len(), 2, "b lists the file just removed");
    });
}

/// Both columns show the graveyard. An entry `a` restores or purges leaves
/// `b`'s rows with it.
#[test]
fn an_entry_taken_in_a_leaves_bs_graveyard_rows() {
    use crate::app::graveyard_ops::GraveyardOp;
    use crate::state::graveyard::Purge;
    for k in ["p", "P", "x", "dd"] {
        let tmp = tempfile::tempdir().unwrap();
        crate::state::with_state_root(tmp.path(), || {
            let (mut app, _a, _b) = two_columns(tmp.path(), &[], &[]);
            bury_versions(tmp.path(), &["older", "newer"]);
            app.state.open_graveyard_view();
            keyboard_in(&mut app, state::Side::Left);
            app.state.open_graveyard_view();
            for c in k.chars() {
                for effect in app.handle_key(key(c)).unwrap() {
                    let entry = match effect {
                        Effect::Graveyard(GraveyardOp::Purge { entry }) => entry,
                        // A restore, as its worker does.
                        Effect::Graveyard(op @ GraveyardOp::Restore { .. }) => {
                            let outcome = crate::app::graveyard_ops::run_graveyard_op(op);
                            app.file_graveyard_outcome(outcome);
                            continue;
                        }
                        effect => panic!("{effect:?}"),
                    };
                    // As its worker does, but for the trash, which is the user's.
                    Graveyard::delete_entry(&entry);
                    app.file_graveyard_outcome(GraveyardOutcome::PurgedOne {
                        filename: entry.filename,
                        result: Ok(Purge::Moved),
                    });
                }
            }
            app.apply_graveyard_outcomes();
            assert_eq!(app.state.graveyard.len(), 1, "premise: {k} took one");
            assert_eq!(b_col(&app).rows.len(), 1, "{k}: b's rows");
        });
    }
}
