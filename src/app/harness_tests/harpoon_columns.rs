//! One worktree has one harpoon list (#2508), whoever shows it: two columns,
//! two open projects, or two spycs. A change made in one is there in the
//! others, and none of them puts back what another took out.

use super::*;
use crate::state::Harpoon;
use state::Side;
use std::path::{Path, PathBuf};

/// `base/wt`, a repo holding `one`, `two`, `three` and `sub/`, and
/// `base/other`, a second one: a column lists either.
fn with_worktrees(test: impl FnOnce(&Path, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(tmp.path()).unwrap();
    let (wt, other) = (base.join("wt"), base.join("other"));
    for repo in [&wt, &other] {
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        gix::init(repo).unwrap();
        for name in ["one", "two", "three"] {
            std::fs::write(repo.join(name), name).unwrap();
        }
    }
    crate::state::with_state_root(&base.join("state"), || test(&wt, &other));
}

/// A spyc whose column `a` lists `dir`, homed there.
fn spyc_at(dir: &Path) -> App {
    let mut app = App::test_app(dir.to_path_buf());
    app.state.active_project_mut().home = Some(dir.to_path_buf());
    app.state.chdir(dir).unwrap();
    app.reconcile_harpoon();
    app
}

/// [`spyc_at`], with `b` opened beside `a` by `^s n` and `a` focused.
fn two_columns_at(dir: &Path) -> App {
    let mut app = spyc_at(dir);
    ctrl(&mut app, 's');
    press(&mut app, "n");
    assert_eq!(app.focused_side(), Side::Right, "premise: ^s n opened b");
    focus(&mut app, Side::Left);
    app
}

/// Press `keys` one at a time, running each chdir they ask for as the loop
/// does.
fn press(app: &mut App, keys: &str) {
    for c in keys.chars() {
        let effects = app.handle_key(key(c)).unwrap();
        run_chdirs(app, effects);
        app.land_open_folders();
    }
}

fn run_chdirs(app: &mut App, effects: Vec<Effect>) {
    let effects = app.open_folders(effects);
    for effect in effects {
        if let Effect::ChangeDir {
            path,
            focus,
            on_ok,
            err_prefix,
        } = effect
        {
            app.state
                .change_dir(&path, focus.as_deref(), on_ok.as_deref(), err_prefix);
            app.reconcile_harpoon();
        }
    }
}

fn ctrl(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
        .unwrap();
}

/// `^a h` or `^a l`.
fn focus(app: &mut App, side: Side) {
    ctrl(app, 'a');
    press(app, if side == Side::Left { "h" } else { "l" });
    assert_eq!(app.focused_side(), side, "premise: the focus moved");
}

/// Put the focused column's cursor on `path` and press `keys`.
fn press_on(app: &mut App, path: &Path, keys: &str) {
    app.state.focus_on_path(path);
    let cur = app.state.cur();
    assert_eq!(
        cur.rows.get(cur.cursor.index).map(|r| r.path.as_path()),
        Some(path),
        "premise: the cursor is on the file"
    );
    press(app, keys);
}

/// Go to `dir` in the focused column, by `J`.
fn go_to(app: &mut App, dir: &Path) {
    press(app, "J");
    if let Mode::Prompting(p) = &mut app.state.mode {
        p.buffer = String::new();
        if let Some(ed) = p.editor.as_mut() {
            ed.set_content("");
        }
    }
    press(app, &dir.display().to_string());
    let effects = app
        .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .unwrap();
    run_chdirs(app, effects);
    assert_eq!(app.state.cur().listing.dir, dir, "premise: J went there");
}

fn names(h: &Harpoon) -> Vec<String> {
    h.slots
        .iter()
        .map(|p: &PathBuf| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// The list saved for the worktree `wt`.
fn saved(wt: &Path) -> Vec<String> {
    names(&Harpoon::load(wt))
}

/// The list `side`'s column holds.
fn held(app: &App, side: Side) -> Vec<String> {
    names(app.state.col(side).harpoon.as_ref().expect("a list"))
}

/// The saved list and both columns' are `want`.
fn assert_one_list(app: &App, wt: &Path, want: &[&str]) {
    assert_eq!(saved(wt), want, "the saved list");
    assert_eq!(held(app, Side::Left), want, "column a's list");
    assert_eq!(held(app, Side::Right), want, "column b's list");
}

#[test]
fn an_entry_added_in_each_column_is_in_both() {
    with_worktrees(|wt, _| {
        let mut app = two_columns_at(wt);
        press_on(&mut app, &wt.join("one"), "Ha");
        focus(&mut app, Side::Right);
        press_on(&mut app, &wt.join("two"), "Ha");
        assert_one_list(&app, wt, &["one", "two"]);
        assert_eq!(app.flash_text(), Some("harpoon[2] two"));
    });
}

#[test]
fn an_entry_removed_in_one_column_stays_out_when_the_other_changes_the_list() {
    with_worktrees(|wt, _| {
        let mut app = spyc_at(wt);
        press_on(&mut app, &wt.join("one"), "Ha");
        press_on(&mut app, &wt.join("two"), "Ha");
        ctrl(&mut app, 's');
        press(&mut app, "n");
        focus(&mut app, Side::Left);
        press_on(&mut app, &wt.join("one"), "Hx");
        focus(&mut app, Side::Right);
        press_on(&mut app, &wt.join("three"), "Ha");
        assert_one_list(&app, wt, &["two", "three"]);
        press_on(&mut app, &wt.join("one"), "Hx");
        assert_eq!(app.flash_text(), Some("harpoon: not in list — one"));
    });
}

/// `J` and `dd` in the `Hh` menu, each followed by a change in the other
/// column.
#[test]
fn a_menu_change_in_one_column_is_kept_by_the_other() {
    with_worktrees(|wt, _| {
        let mut app = two_columns_at(wt);
        press_on(&mut app, &wt.join("one"), "Ha");
        press_on(&mut app, &wt.join("two"), "Ha");
        focus(&mut app, Side::Right);
        press(&mut app, "HhJq");
        assert_one_list(&app, wt, &["two", "one"]);
        focus(&mut app, Side::Left);
        press_on(&mut app, &wt.join("three"), "Ha");
        assert_one_list(&app, wt, &["two", "one", "three"]);
        press(&mut app, "Hhddq");
        focus(&mut app, Side::Right);
        press(&mut app, "HhKJq");
        assert_one_list(&app, wt, &["three", "one"]);
    });
}

/// A column limited to the list by `=h` draws what the other one adds.
#[test]
fn the_other_columns_harpoon_filter_follows_the_change() {
    with_worktrees(|wt, _| {
        let mut app = spyc_at(wt);
        press_on(&mut app, &wt.join("one"), "Ha");
        ctrl(&mut app, 's');
        press(&mut app, "n=h");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        let drawn = |app: &App| -> Vec<PathBuf> {
            let rows = &app.state.col(Side::Right).rows;
            rows.iter().map(|r| r.path.clone()).collect()
        };
        assert_eq!(drawn(&app), [wt.join("one")], "premise: b is limited");
        focus(&mut app, Side::Left);
        press_on(&mut app, &wt.join("two"), "Ha");
        assert_eq!(drawn(&app), [wt.join("one"), wt.join("two")]);

        // b's cursor stays on its file when the row above it goes.
        focus(&mut app, Side::Right);
        app.state.focus_on_path(&wt.join("two"));
        focus(&mut app, Side::Left);
        press_on(&mut app, &wt.join("one"), "Hx");
        press_on(&mut app, &wt.join("three"), "Ha");
        assert_eq!(drawn(&app), [wt.join("three"), wt.join("two")]);
        let b = app.state.col(Side::Right);
        assert_eq!(b.rows[b.cursor.index].path, wt.join("two"));
    });
}

/// Leaving a worktree writes nothing over what the other column saved there,
/// and coming back shows it.
#[test]
fn a_column_that_leaves_the_worktree_and_comes_back_loses_nothing() {
    with_worktrees(|wt, other| {
        let mut app = two_columns_at(wt);
        press_on(&mut app, &wt.join("one"), "Ha");
        focus(&mut app, Side::Right);
        go_to(&mut app, other);
        assert_eq!(saved(wt), ["one"], "b left");
        press_on(&mut app, &other.join("three"), "Ha");
        focus(&mut app, Side::Left);
        press_on(&mut app, &wt.join("two"), "Ha");
        assert_eq!(held(&app, Side::Right), ["three"], "b has its own list");
        focus(&mut app, Side::Right);
        go_to(&mut app, wt);
        assert_one_list(&app, wt, &["one", "two"]);
        assert_eq!(saved(other), ["three"]);
    });
}

#[test]
fn two_open_projects_on_one_worktree_have_one_list() {
    with_worktrees(|wt, _| {
        let mut app = spyc_at(wt);
        let x = app.state.active;
        let sub = wt.join("sub");
        std::fs::write(sub.join("four"), "four").unwrap();
        let y = app.add_test_project(&sub);
        app.switch_project(y);
        go_to(&mut app, &sub);
        assert!(held(&app, Side::Left).is_empty(), "premise: a list, empty");
        app.switch_project(x);
        press_on(&mut app, &wt.join("one"), "Ha");
        app.switch_project(y);
        assert_eq!(held(&app, Side::Left), ["one"], "y shows x's entry");
        press_on(&mut app, &sub.join("four"), "Ha");
        app.switch_project(x);
        assert_eq!(held(&app, Side::Left), ["one", "four"]);
        assert_eq!(saved(wt), ["one", "four"]);
    });
}

/// A second `App` over the same state directory shares nothing with the
/// first but the file, as a second spyc does.
#[test]
fn a_change_in_a_second_spyc_is_kept() {
    with_worktrees(|wt, _| {
        let (mut first, mut second) = (spyc_at(wt), spyc_at(wt));
        press_on(&mut first, &wt.join("one"), "Ha");
        press_on(&mut second, &wt.join("two"), "Ha");
        assert_eq!(saved(wt), ["one", "two"]);
        press_on(&mut first, &wt.join("one"), "Hx");
        press_on(&mut second, &wt.join("three"), "Ha");
        assert_eq!(saved(wt), ["two", "three"], "the removal holds");
        assert_eq!(held(&second, Side::Left), ["two", "three"]);
    });
}

/// Leaving a worktree saves nothing over what a second spyc changed there.
#[test]
fn a_column_that_leaves_the_worktree_keeps_a_second_spycs_change() {
    with_worktrees(|wt, other| {
        let (mut first, mut second) = (spyc_at(wt), spyc_at(wt));
        press_on(&mut first, &wt.join("one"), "Ha");
        press_on(&mut second, &wt.join("two"), "Ha");
        go_to(&mut first, other);
        assert_eq!(saved(wt), ["one", "two"]);
    });
}

/// `Hh` and `H1` read the list again first, so a second spyc's change is there
/// at once; a digit in the open menu goes to the slot the menu shows.
#[test]
fn the_menu_and_a_jump_show_what_a_second_spyc_saved() {
    with_worktrees(|wt, _| {
        let (mut first, mut second) = (spyc_at(wt), spyc_at(wt));
        let at = |app: &App| {
            let cur = app.state.cur();
            cur.rows[cur.cursor.index].path.clone()
        };
        press_on(&mut first, &wt.join("one"), "Ha");
        press(&mut second, "H1");
        assert_eq!(at(&second), wt.join("one"), "{:?}", second.flash_text());

        press_on(&mut first, &wt.join("two"), "Ha");
        press(&mut second, "Hh");
        assert_eq!(held(&second, Side::Left), ["one", "two"]);
        press(&mut first, "HhJq");
        assert_eq!(saved(wt), ["two", "one"], "premise: reordered");
        press(&mut second, "2");
        assert_eq!(at(&second), wt.join("two"), "the slot the menu showed");
    });
}

/// The menu's `dd` takes out the entry it shows, wherever a second spyc has
/// moved it since the menu opened.
#[test]
fn the_menu_deletes_the_entry_it_shows_when_a_second_spyc_reordered_the_list() {
    with_worktrees(|wt, _| {
        let mut first = spyc_at(wt);
        for name in ["one", "two", "three"] {
            press_on(&mut first, &wt.join(name), "Ha");
        }
        let mut second = spyc_at(wt);
        press(&mut first, "Hh");
        press(&mut second, "HhJq");
        assert_eq!(saved(wt), ["two", "one", "three"], "premise: reordered");
        press(&mut first, "ddq");
        assert_eq!(saved(wt), ["two", "three"]);
        assert_eq!(held(&first, Side::Left), ["two", "three"]);
    });
}

/// `=h` and `:limit h` list what a second spyc saved, with no other harpoon
/// key first.
#[test]
fn a_harpoon_limit_shows_what_a_second_spyc_saved() {
    with_worktrees(|wt, _| {
        let (mut first, mut typed) = (spyc_at(wt), spyc_at(wt));
        let mut command = spyc_at(wt);
        press_on(&mut first, &wt.join("one"), "Ha");
        press(&mut typed, "=h");
        typed
            .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        command.dispatch_command("limit harpoon");
        for (how, app) in [("=h", &typed), (":limit harpoon", &command)] {
            let rows = &app.state.cur().rows;
            let rows: Vec<_> = rows.iter().map(|r| r.path.clone()).collect();
            assert_eq!(rows, [wt.join("one")], "{how}: {:?}", app.flash_text());
        }
    });
}

/// A change whose save failed is still there in a column opened later on that
/// worktree, and in the list the next save writes.
#[test]
fn a_column_opened_after_a_failed_save_keeps_the_unsaved_entry() {
    with_worktrees(|wt, _| {
        let mut app = spyc_at(wt);
        press_on(&mut app, &wt.join("one"), "Ha");
        // A directory where the saved list goes, so the save fails.
        let file = Harpoon::disk_path(wt).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        press_on(&mut app, &wt.join("two"), "Ha");
        let flash = app.flash_text().unwrap_or_default().to_owned();
        assert!(flash.contains("harpoon save failed"), "premise: {flash}");
        std::fs::remove_dir(&file).unwrap();

        ctrl(&mut app, 's');
        press(&mut app, "n");
        assert_eq!(app.focused_side(), Side::Right, "premise: b opened");
        assert_eq!(held(&app, Side::Right), ["one", "two"], "b's list");
        press_on(&mut app, &wt.join("three"), "Ha");
        assert_one_list(&app, wt, &["one", "two", "three"]);
    });
}

/// What `Hh` reads again in one column the other has too.
#[test]
fn a_second_spycs_change_read_in_one_column_is_in_the_other() {
    with_worktrees(|wt, _| {
        let mut first = two_columns_at(wt);
        press_on(&mut spyc_at(wt), &wt.join("one"), "Ha");
        assert!(held(&first, Side::Right).is_empty(), "premise");
        press(&mut first, "Hhq");
        assert_one_list(&first, wt, &["one"]);
    });
}

/// The menu's cursor follows the entry `J` or `K` moves, so the next key
/// moves the same one on.
#[test]
fn the_menus_cursor_follows_the_entry_it_moves() {
    with_worktrees(|wt, _| {
        let mut app = spyc_at(wt);
        for name in ["one", "two", "three"] {
            press_on(&mut app, &wt.join(name), "Ha");
        }
        press(&mut app, "HhJJ");
        assert_eq!(saved(wt), ["two", "three", "one"], "J twice");
        press(&mut app, "KKq");
        assert_eq!(saved(wt), ["one", "two", "three"], "K twice");
    });
}

/// `dd` on the menu's last entry leaves its cursor on the one that is last
/// then, which the next `dd` takes out.
#[test]
fn the_menus_cursor_stays_on_the_list_as_its_last_entry_goes() {
    with_worktrees(|wt, _| {
        let mut app = spyc_at(wt);
        for name in ["one", "two", "three"] {
            press_on(&mut app, &wt.join(name), "Ha");
        }
        press(&mut app, "HhGdd");
        assert_eq!(saved(wt), ["one", "two"], "premise: the last one went");
        press(&mut app, "ddq");
        assert_eq!(saved(wt), ["one"]);
    });
}

/// A change that couldn't be saved is said, with its cause, and is saved as
/// its column leaves the worktree.
#[test]
fn an_unsaved_change_is_said_and_saved_as_the_column_leaves() {
    with_worktrees(|wt, other| {
        let mut app = spyc_at(wt);
        let list = Harpoon::disk_path(wt).unwrap();
        std::fs::create_dir_all(&list).unwrap();
        press_on(&mut app, &wt.join("one"), "Ha");
        let said = app.flash_text().unwrap_or_default().to_string();
        assert!(
            said.starts_with("harpoon save failed: "),
            "the failed save wasn't said: {said:?}"
        );
        assert_eq!(held(&app, Side::Left), ["one"], "premise: it is kept");
        std::fs::remove_dir(&list).unwrap();
        go_to(&mut app, other);
        assert_eq!(saved(wt), ["one"]);
    });
}
