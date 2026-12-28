//! A file whose name changed case by another program (`mv notes Notes` in a pane), on a
//! disk that takes the two names for one: its pick. Where they are
//! two files, nothing here changes.

use super::*;
use crate::fs::{Entry, Listing};
use state::Side;
use std::path::{Path, PathBuf};

fn with_work(check: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let work = std::fs::canonicalize(tmp.path()).unwrap().join("up/work");
        std::fs::create_dir_all(&work).unwrap();
        check(&mut App::test_app(work.clone()), &work);
    });
}

fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

fn rename(work: &Path, from: &str, to: &str) {
    std::fs::rename(work.join(from), work.join(to)).unwrap();
}

/// Whether the disk of `work` takes two names of different case for one.
fn takes_two_for_one(work: &Path) -> bool {
    write(&work.join("probe"), "");
    let one = work.join("PROBE").exists();
    std::fs::remove_file(work.join("probe")).unwrap();
    one
}

fn pick(app: &mut App, side: Side, at: &Path) {
    app.state.col_mut(side).picks.insert(at);
}

fn focus(app: &mut App, side: Side) {
    let split = app.state.active_project_mut().vsplit.as_mut();
    split.unwrap().focus = side;
}

/// What `side` has picked, by name.
fn picked(app: &App, side: Side) -> Vec<String> {
    let name = |at: PathBuf| at.file_name().unwrap().to_string_lossy().into_owned();
    let picks = app.state.col(side).picks.sorted();
    picks.into_iter().map(name).collect()
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(key(c)).unwrap();
    }
}

/// Type `verb` and `dest` and do it as the loop does, `meanwhile` before it lands.
#[cfg(target_os = "macos")]
fn asked(app: &mut App, verb: char, dest: &str, meanwhile: impl FnOnce(&mut App)) -> String {
    typed(app, &format!("{verb}{dest}"));
    let effects = app.handle_key(KeyEvent::from(KeyCode::Enter)).unwrap();
    let mut done = Vec::new();
    for effect in effects {
        if let Effect::FileOp(op) = effect {
            let (work, _) = app.file_work(op);
            done.push(std::thread::scope(|s| s.spawn(work).join().unwrap()));
        }
    }
    assert!(!done.is_empty(), "a file operation");
    meanwhile(app);
    for done in done {
        app.runtime.file_results.land(done);
    }
    app.apply_file_outcomes();
    app.flash_text().unwrap_or_default().to_owned()
}

/// It is the same file, so it stays picked, by the name the list has. Of two files, as on
/// most disks of Linux, the one that was picked has gone, and nothing is said of the other.
#[test]
fn a_pick_goes_over_to_the_new_form_of_its_name() {
    for held in ["notes", "notes/in"] {
        with_work(|app, work| {
            let want = if takes_two_for_one(work) {
                "Notes"
            } else {
                "notes"
            };
            write(&work.join(held), "mine");
            write(&work.join("z"), "z");
            app.open_second_commander_at(work);
            for side in [Side::Left, Side::Right] {
                focus(app, side);
                app.state.refresh_listing();
                pick(app, side, &work.join("notes"));
            }
            rename(work, "notes", "Notes");
            app.state.refresh_listing();
            assert_eq!(picked(app, Side::Right), [want], "{held}, by a refresh");
            let read = Listing::read(work).unwrap();
            app.state.install_relisted(Side::Left, read);
            assert_eq!(picked(app, Side::Left), [want], "{held}, by a worker");
        });
    }
}

/// Another file came by the other form of the name: the pick was not of that one.
#[test]
fn a_pick_ends_when_the_other_form_is_of_another_file() {
    with_work(|app, work| {
        let one = takes_two_for_one(work);
        write(&work.join("taken"), "mine");
        app.state.refresh_listing();
        pick(app, Side::Left, &work.join("taken"));
        std::fs::remove_file(work.join("taken")).unwrap();
        write(&work.join("Taken"), "theirs");
        app.state.refresh_listing();
        let left = picked(app, Side::Left);
        assert_eq!(left, if one { vec![] } else { vec!["taken"] });
    });
}

/// The list was read between the two, and had neither.
#[test]
fn a_pick_ends_when_its_file_was_gone_from_the_list_before() {
    with_work(|app, work| {
        let one = takes_two_for_one(work);
        write(&work.join("taken"), "mine");
        app.state.refresh_listing();
        pick(app, Side::Left, &work.join("taken"));
        rename(work, "taken", "away");
        app.state.refresh_listing();
        assert_eq!(picked(app, Side::Left), ["taken"], "as of any that went");
        rename(work, "away", "Taken");
        app.state.refresh_listing();
        let left = picked(app, Side::Left);
        assert_eq!(left, if one { vec![] } else { vec!["taken"] });
    });
}

/// A list that has both names is of a disk where they are two files, on a Mac too: when
/// the picked one goes, as an editor that writes it anew has it go, its pick waits for it.
#[test]
fn a_pick_stays_where_the_two_names_are_two_files() {
    with_work(|app, work| {
        let list = |names: &[&str]| {
            let mut list = Listing::empty(work.to_path_buf());
            let entry = |name: &&str| Entry::deleted_placeholder(work, name);
            list.entries = names.iter().map(entry).collect();
            list
        };
        app.state
            .apply_refreshed_listing(list(&["Notes", "notes", "z"]));
        pick(app, Side::Left, &work.join("notes"));
        app.state.apply_refreshed_listing(list(&["Notes", "z"]));
        assert_eq!(picked(app, Side::Left), ["notes"]);
        app.state
            .apply_refreshed_listing(list(&["Notes", "notes", "z"]));
        assert_eq!(picked(app, Side::Left), ["notes"]);
    });
}

/// `sub` is `Sub` since the column went there, and its list still has the old path.
#[cfg(target_os = "macos")]
#[test]
fn a_pick_in_a_folder_whose_own_name_changed_goes_over_too() {
    with_work(|app, work| {
        write(&work.join("sub/notes"), "mine");
        app.state.chdir(&work.join("sub")).unwrap();
        pick(app, Side::Left, &work.join("sub/notes"));
        rename(work, "sub", "Sub");
        rename(work, "Sub/notes", "Sub/Notes");
        app.state.refresh_listing();
        assert_eq!(picked(app, Side::Left), ["Notes"]);
        let col = app.state.cur();
        let pick = col.picks.sorted().remove(0);
        assert!(col.rows.iter().any(|row| row.path == pick), "{pick:?}");
    });
}

/// With `=!` the list is of what is picked, and shows it still.
#[cfg(target_os = "macos")]
#[test]
fn the_filter_of_picks_shows_it_by_its_new_name() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        write(&work.join("z"), "z");
        app.state.refresh_listing();
        pick(app, Side::Left, &work.join("notes"));
        app.state.cur_mut().temp_filter = Some("!".into());
        rename(work, "notes", "Notes");
        app.state.refresh_listing();
        let rows = app.state.cur().rows.iter();
        let rows: Vec<_> = rows.map(|row| row.display.clone()).collect();
        assert_eq!(rows, ["Notes"]);
    });
}

/// A copy of `notes` fails once `meanwhile` was done: what is picked again.
#[cfg(target_os = "macos")]
fn picked_again(meanwhile: impl FnOnce(&mut App, &Path)) -> Vec<String> {
    let mut left = Vec::new();
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        write(&work.join("old/notes/x"), "theirs");
        app.state.refresh_listing();
        pick(app, Side::Left, &work.join("notes"));
        let said = asked(app, 'c', "old", |app| {
            assert!(app.state.cur().picks.is_empty(), "they went as it began");
            meanwhile(app, work);
        });
        assert!(said.starts_with("error: "), "{said}");
        left = picked(app, Side::Left);
        app.state.refresh_listing();
        assert_eq!(picked(app, Side::Left), left, "once it was read again");
    });
    left
}

#[cfg(target_os = "macos")]
#[test]
fn a_copy_that_fails_picks_the_file_by_the_name_it_has() {
    let mv = |work: &Path| rename(work, "notes", "Notes");
    assert_eq!(picked_again(|_, _| {}), ["notes"]);
    assert_eq!(picked_again(|_, work| mv(work)), ["Notes"]);
    let read = picked_again(|app, work| {
        mv(work);
        app.state.refresh_listing();
    });
    assert_eq!(read, ["Notes"], "read before it failed");
    // Another file by then.
    let none: [&str; 0] = [];
    let another = picked_again(|_, work| {
        std::fs::remove_file(work.join("notes")).unwrap();
        write(&work.join("Notes"), "theirs");
    });
    assert_eq!(another, none);
}

/// A copy in `b` that fails is of a list no one read again.
#[cfg(target_os = "macos")]
#[test]
fn a_copy_that_fails_in_the_other_column_too() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        write(&work.join("old/notes/x"), "theirs");
        app.open_second_commander_at(work);
        focus(app, Side::Right);
        app.state.refresh_listing();
        pick(app, Side::Right, &work.join("notes"));
        asked(app, 'c', "old", |app| {
            rename(work, "notes", "Notes");
            focus(app, Side::Left);
        });
        focus(app, Side::Right);
        app.state.refresh_listing();
        assert_eq!(picked(app, Side::Right), ["Notes"]);
    });
}
