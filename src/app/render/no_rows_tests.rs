//! What a list with no rows says (#2900), in whole frames: why it has none, and
//! the key that changes that, as the user has the keys bound. A folder is never
//! called empty while spyc doesn't know that it is.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use crate::app::state::{GitWorkerResult, Side};
use crate::app::{App, View};
use crate::keymap::UserKeymap;
use crate::ui::list_view::{GitChange, GitFileStatus};

const EMPTY: &str = "This folder is empty";

/// An `App` in a folder that holds `names`, read from the disk.
fn in_folder(names: &[&str], test: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("here");
    std::fs::create_dir(&dir).unwrap();
    for name in names {
        std::fs::write(dir.join(name), "").unwrap();
    }
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(dir.clone());
        app.state.learned.menu_seen = true;
        app.state.refresh_listing();
        test(&mut app, &dir);
    });
}

fn drawn(app: &mut App, (width, height): (u16, u16)) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let row = |y| (0..width).map(move |x| buf[(x, y)].symbol());
    let rows = (0..height).map(|y| row(y).collect::<String>().trim_end().to_owned());
    rows.collect::<Vec<_>>().join("\n")
}

/// The frame at 80x24 and at 40x10, as in a folder whose name is always the same.
fn both_sizes(app: &mut App) -> String {
    for side in [Side::Left, Side::Right] {
        if app.state.get_col(side).is_some() {
            app.state.col_mut(side).listing.dir = PathBuf::from("/projects/demo");
        }
    }
    let mut out = String::new();
    for size in [(80, 24), (40, 10)] {
        writeln!(out, "{} x {}\n{}", size.0, size.1, drawn(app, size)).unwrap();
    }
    out
}

fn says(app: &mut App, words: &str) -> bool {
    drawn(app, (100, 24)).contains(words)
}

fn bind(app: &mut App, lines: &[&str]) {
    let parsed = lines.iter().map(|l| crate::config::dsl::parse(l).unwrap());
    app.state.active_project_mut().user_keymap =
        UserKeymap::from_bindings(parsed.flatten().collect());
}

fn press(app: &mut App, c: char) {
    let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
    app.handle_key(key).unwrap();
}

fn filter(app: &mut App, pattern: &str) {
    app.state.cur_mut().temp_filter = Some(pattern.into());
    app.state.rebuild_rows();
}

#[test]
fn an_empty_inventory() {
    in_folder(&["a.txt"], |app, _| {
        app.state.toggle_inventory_view();
        insta::assert_snapshot!(both_sizes(app));
    });
}

#[test]
fn an_empty_graveyard() {
    in_folder(&["a.txt"], |app, _| {
        app.state.open_graveyard_view();
        insta::assert_snapshot!(both_sizes(app));
    });
}

#[test]
fn an_empty_folder() {
    in_folder(&[], |app, _| insta::assert_snapshot!(both_sizes(app)));
}

#[test]
fn a_folder_whose_entries_are_all_hidden() {
    in_folder(&[".env", ".profile", "main.o"], |app, _| {
        insta::assert_snapshot!(both_sizes(app));
    });
}

#[test]
fn a_filter_that_nothing_matches() {
    in_folder(&["a.txt", ".env"], |app, _| {
        filter(app, "*.rs");
        insta::assert_snapshot!(both_sizes(app));
    });
}

/// Each column says why it has no rows itself.
#[test]
fn two_columns_with_no_rows() {
    in_folder(&[], |app, dir| {
        app.open_second_commander_at(dir);
        app.state.flash = None;
        app.state.cur_mut().view = View::Inventory;
        let inventory = app.state.focused_side();
        app.state.rebuild_rows_for(inventory);
        insta::assert_snapshot!(both_sizes(app));
    });
}

/// The keys are named that show what is hidden: one, or both where it takes
/// both.
#[test]
fn what_the_masks_hide_is_counted_with_the_keys_that_show_it() {
    for (names, count, keys) in [
        (&[".env"][..], "1 entry here is hidden", "a shows it"),
        (&[".a", ".b"], "2 entries here are hidden", "a shows them"),
        (&["main.o"], "1 entry here is hidden", "o shows it"),
        (&[".git"], "1 entry here is hidden", "a and o show it"),
        (
            &[".a", "b.o"],
            "2 entries here are hidden",
            "a and o show them",
        ),
    ] {
        in_folder(names, |app, _| {
            assert!(says(app, count), "{names:?}: {count}");
            assert!(says(app, keys), "{names:?}: {keys}");
            for key in keys.split(" show").next().unwrap().split(" and ") {
                press(app, key.chars().next().unwrap());
            }
            assert!(!says(app, "hidden"), "{names:?}: {keys} didn't show it");
        });
    }
}

#[test]
fn a_rebound_key_shows_and_one_with_no_key_is_left_out() {
    in_folder(&[".env"], |app, _| {
        bind(app, &["map X toggle_mask =1", "unmap a"]);
        assert!(says(app, "X shows it"));
        bind(app, &["unmap a"]);
        assert!(says(app, "1 entry here is hidden") && !says(app, "shows it"));

        app.state.toggle_inventory_view();
        bind(app, &["map K take", "map I toggle_inventory_view"]);
        assert!(says(app, "K takes files here, I goes back"));
        // The view's own `Esc` goes back whatever the user bound.
        bind(app, &["unmap y", "unmap i"]);
        assert!(says(app, "Esc goes back") && !says(app, "takes files"));
    });
}

/// `:hints off` takes the line of keys away, as it does every other hint.
#[test]
fn with_the_hints_off_only_the_reason_shows() {
    in_folder(&[], |app, _| {
        app.state.toggle_inventory_view();
        app.state.hints_off = true;
        assert!(says(app, "The inventory is empty") && !says(app, "goes back"));
    });
}

/// A name its folder gives, of a file that can't be looked at, isn't listed.
#[test]
fn a_folder_whose_files_cant_be_looked_at_is_not_called_empty() {
    use std::os::unix::fs::PermissionsExt;
    in_folder(&["a.txt"], |app, dir| {
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(dir, mode(0o400)).unwrap();
        app.state.refresh_listing();
        let shown = drawn(app, (100, 24));
        std::fs::set_permissions(dir, mode(0o700)).unwrap();
        assert!(app.state.cur().rows.is_empty(), "premise: none is listed");
        assert!(!shown.contains(EMPTY), "{shown}");
        assert!(shown.contains("The files here can't be read"), "{shown}");
    });
}

/// A list cut short may lack the names of any folder in its archive.
#[test]
fn a_list_cut_short_is_not_called_empty() {
    in_folder(&[], |app, _| {
        assert!(says(app, EMPTY), "premise");
        app.state.cur_mut().listing.truncated = true;
        assert!(!says(app, EMPTY));
    });
}

#[test]
fn a_deleted_files_row_is_shown_and_no_words() {
    in_folder(&[], |app, _| {
        let deleted = GitFileStatus::unstaged(GitChange::Deleted);
        let files = std::iter::once(("gone.rs".to_string(), deleted)).collect();
        app.state.cur_mut().git.set(Some("main*".into()), files);
        app.state.rebuild_rows();
        assert!(says(app, "gone.rs") && !says(app, EMPTY));
        // With that row filtered out it is the filter that shows none.
        filter(app, "*.txt");
        assert!(says(app, "Nothing listed matches =*.txt") && !says(app, EMPTY));
    });
}

/// `=git` has nothing to go by until Git's first walk lands, which draws the
/// answer even where it finds no change.
#[test]
fn the_git_filter_waits_for_gits_answer() {
    in_folder(&["a.txt"], |app, dir| {
        let root = dir.to_path_buf();
        app.state.cur_mut().git_cache.current_repo_root = Some(root.clone());
        filter(app, "git");
        assert!(!says(app, "Nothing listed"), "before Git answered");
        let walk = || GitWorkerResult {
            generation: app.state.cur().git_cache.git_generation,
            repo_root: root.clone(),
            project: app.state.active,
            side: Side::Left,
            entries: Some(Vec::new()),
            index_mtime: Some(std::time::UNIX_EPOCH),
            head_mtime: Some(std::time::UNIX_EPOCH),
            excludes: crate::git::excludes::Stamp::default(),
        };
        let (first, second) = (walk(), walk());
        assert!(app.apply_git_worker_result(first), "a frame is drawn");
        assert!(says(app, "Nothing listed matches =git"));
        assert!(!app.apply_git_worker_result(second), "and no other");
    });
}

/// The keys of an empty inventory and graveyard do nothing wrong, and `Esc`
/// goes back.
#[test]
fn the_keys_of_an_empty_view_are_as_they_were() {
    let show: [fn(&mut App); 2] = [
        |app| app.state.toggle_inventory_view(),
        |app| app.state.open_graveyard_view(),
    ];
    for show in show {
        in_folder(&["a.txt"], |app, dir| {
            show(app);
            let view = app.state.cur().view;
            for c in "jkGtxdp".chars() {
                press(app, c);
                drawn(app, (80, 24));
            }
            assert_eq!(app.state.cur().view, view);
            assert_eq!(app.state.cur().cursor.index, 0);
            let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
            app.handle_key(esc).unwrap();
            app.handle_key(esc).unwrap();
            assert_eq!(app.state.cur().view, View::Dir);
            assert!(dir.join("a.txt").exists());
        });
    }
}
