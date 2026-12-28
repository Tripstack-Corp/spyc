//! A file whose name changed case by another program (`mv notes Notes` in a pane), on a
//! disk that takes the two names for one: its pick, its diff and its blame. Where they are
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

mod in_git {
    use super::*;
    use crate::git::test_support::run_git;

    /// A repository with `names` committed, each then changed.
    fn committed(work: &Path, names: &[&str]) {
        for name in names {
            write(&work.join(name), "one\n");
        }
        run_git(work, &["init", "-q", "--initial-branch=main"]);
        run_git(work, &["add", "."]);
        run_git(work, &["commit", "-q", "-m", "c1"]);
        for name in names {
            write(&work.join(name), &format!("one\nmore of {name}\n"));
        }
    }

    /// What `keys` show with the cursor on `name`: the pager's text, or what is flashed.
    fn shown(app: &mut App, name: &str, keys: &str) -> String {
        app.view.project_mut().pager = None;
        let dir = app.state.cur().listing.dir.clone();
        app.state.chdir(&dir).unwrap();
        let col = app.state.cur_mut();
        let at = col.rows.iter().position(|row| row.path.ends_with(name));
        col.cursor.index = at.unwrap_or_else(|| panic!("no row {name}"));
        typed(app, keys);
        match app.land_git_view() {
            Some((_, text)) => text,
            None => app.flash_text().unwrap_or_default().to_owned(),
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_shows_its_changes_and_its_blame() {
        with_work(|app, work| {
            committed(work, &["notes", "z"]);
            rename(work, "notes", "Notes");
            for keys in ["gd", "gu"] {
                let text = shown(app, "Notes", keys);
                assert!(text.contains("more of notes"), "{keys}: {text}");
                assert!(!text.contains("more of z"), "{keys}: {text}");
            }
            let blame = shown(app, "Notes", "gb");
            assert!(blame.contains("one"), "{blame}");
            // Git stages nothing for `add Notes`.
            run_git(work, &["add", "-u"]);
            let staged = shown(app, "Notes", "gD");
            assert!(staged.contains("more of notes"), "{staged}");
        });
    }

    /// The folder's own row, and a file in it whose name changed too.
    #[cfg(target_os = "macos")]
    #[test]
    fn so_does_a_folder_and_what_is_in_it() {
        with_work(|app, work| {
            committed(work, &["sub/in/notes", "sub/z", "z"]);
            rename(work, "sub", "Sub");
            rename(work, "Sub/in/notes", "Sub/in/Notes");
            write(&work.join("Sub/fresh"), "a new one\n");
            for keys in ["gd", "gu"] {
                let text = shown(app, "Sub", keys);
                for has in ["more of sub/in/notes", "more of sub/z", "a new one"] {
                    assert!(text.contains(has), "{keys}, {has}: {text}");
                }
                assert!(!text.contains("more of z"), "{keys}: {text}");
            }
            app.state.chdir(&work.join("Sub/in")).unwrap();
            for (keys, has) in [("gd", "more of sub/in/notes"), ("gb", "one")] {
                let text = shown(app, "Notes", keys);
                assert!(text.contains(has), "{keys}: {text}");
            }
        });
    }

    /// Every pick has its own name asked for.
    #[cfg(target_os = "macos")]
    #[test]
    fn so_do_several_picks() {
        with_work(|app, work| {
            committed(work, &["a", "notes", "z"]);
            rename(work, "notes", "Notes");
            app.state.chdir(work).unwrap();
            pick(app, Side::Left, &work.join("Notes"));
            pick(app, Side::Left, &work.join("a"));
            typed(app, "gd");
            let (_, text) = app.land_git_view().unwrap();
            assert!(text.contains("more of notes") && text.contains("more of a"));
            assert!(!text.contains("more of z"), "{text}");
        });
    }

    /// The marker of a link stays with the link, whatever it leads to.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_link_is_asked_for_by_its_own_name() {
        with_work(|app, work| {
            write(&work.join("to"), "text\n");
            std::os::unix::fs::symlink("to", work.join("link")).unwrap();
            run_git(work, &["init", "-q", "--initial-branch=main"]);
            run_git(work, &["add", "."]);
            run_git(work, &["commit", "-q", "-m", "c1"]);
            std::fs::remove_file(work.join("link")).unwrap();
            std::os::unix::fs::symlink("elsewhere", work.join("link")).unwrap();
            rename(work, "link", "Link");
            let text = shown(app, "Link", "gd");
            assert!(text.contains("elsewhere"), "{text}");
        });
    }

    /// Where the two are two files each has its own changes.
    #[test]
    fn two_files_have_each_their_own() {
        with_work(|app, work| {
            if takes_two_for_one(work) {
                return;
            }
            committed(work, &["notes", "Notes"]);
            for (name, other) in [("notes", "Notes"), ("Notes", "notes")] {
                let text = shown(app, name, "gd");
                assert!(text.contains(&format!("more of {name}")), "{text}");
                assert!(!text.contains(&format!("more of {other}")), "{text}");
            }
            // One that git doesn't have isn't taken for the other.
            std::fs::remove_file(work.join("notes")).unwrap();
            write(&work.join("NOTES"), "one\n");
            assert_eq!(shown(app, "NOTES", "gb"), "git blame: not tracked at HEAD");
        });
    }

    /// What git doesn't have by any form of its name, and what didn't change.
    #[test]
    fn a_name_git_does_not_have_is_said_to_be_so() {
        with_work(|app, work| {
            committed(work, &["notes"]);
            write(&work.join("notes"), "one\n");
            write(&work.join("fresh"), "new\n");
            assert_eq!(shown(app, "fresh", "gb"), "git blame: not tracked at HEAD");
            assert!(shown(app, "fresh", "gd").contains("new"));
            assert_eq!(shown(app, "notes", "gd"), "no changes");
            assert_eq!(shown(app, "notes", "gD"), "no changes");
        });
    }
}
