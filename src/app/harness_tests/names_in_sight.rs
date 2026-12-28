//! A refused `c`, `M` or `p` names a key only where pressing it shows what is in the way:
//! not past a filter, nor in the inventory's or the graveyard's own view (#2775).

use super::*;
use crate::app::View;
use crate::app::file_ops::run_file_op;
use crate::app::inventory_ops::run_inventory_op;
use crate::state::inventory::Inventory;
use crate::ui::list_view::GitFileStatus;
use state::Side;
use std::path::Path;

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

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(key(c)).unwrap();
    }
}

fn enter(app: &mut App) -> Vec<Effect> {
    app.handle_key(KeyEvent::from(KeyCode::Enter)).unwrap()
}

fn focus(app: &mut App, side: Side) {
    let split = app.state.active_project_mut().vsplit.as_mut();
    split.unwrap().focus = side;
}

/// What is said of `verb` of the picked `from` to `dest`, `meanwhile` done before it lands.
fn said_after(
    app: &mut App,
    (verb, from, dest): (char, &Path, &str),
    meanwhile: impl FnOnce(&mut App),
) -> String {
    app.state.cur_mut().picks.insert(from);
    typed(app, &verb.to_string());
    typed(app, dest);
    let mut ops = enter(app).into_iter().filter_map(|effect| match effect {
        Effect::FileOp(op) => Some(op),
        _ => None,
    });
    let done = run_file_op(ops.next().expect("a file operation"));
    meanwhile(app);
    app.runtime.file_results.land((app.state.active, done));
    app.apply_file_outcomes();
    app.flash_text().unwrap_or_default().to_owned()
}

fn said(app: &mut App, asked: (char, &Path, &str)) -> String {
    said_after(app, asked, |_| {})
}

fn lists(app: &App, name: &str) -> bool {
    let mut rows = app.state.cur().rows.iter();
    rows.any(|row| row.path.ends_with(name))
}

/// Type the filter `filter` in `work`, where `shows` is a folder that it leaves.
fn filtered(app: &mut App, work: &Path, filter: &str, shows: &str) {
    app.state.refresh_listing();
    let col = app.state.cur_mut();
    match filter {
        "h" => _ = col.harpoon_filter_set.insert(work.join(shows)),
        "git" => {
            let changed = GitFileStatus {
                untracked: true,
                ..GitFileStatus::clean()
            };
            col.git.files.insert(format!("{shows}/"), changed);
        }
        _ => col.picks.insert(&work.join(shows)),
    }
    typed(app, "=");
    typed(app, filter);
    enter(app);
    assert_eq!(app.state.cur().temp_filter.as_deref(), Some(filter));
    assert!(lists(app, shows), "={filter} shows {shows}");
}

/// Every kind of filter, over what a mask hides too and over what none does.
#[test]
fn what_a_filter_leaves_out_is_said_to_be_hidden_by_it() {
    let places = [
        ("old", "hidden by the filter"),
        ("x.o", "hidden by the filter and a mask"),
        (".git", "hidden by the filter and a mask"),
    ];
    for filter in ["^notes", "!", "git", "h"] {
        for (verb, (to, how)) in (places.iter()).flat_map(|at| [('M', at), ('c', at)]) {
            with_work(|app, work| {
                let from = work.join("notes");
                write(&from.join("a"), "mine");
                let kind = if verb == 'M' {
                    write(&work.join(to).join("notes/b"), "theirs");
                    "not empty"
                } else {
                    write(&work.join(to).join("notes"), "theirs");
                    "not a folder"
                };
                filtered(app, work, filter, "notes");
                let said = said(app, (verb, &from, to));
                let want = format!("'{to}/notes' is there, {how}, {kind}");
                assert!(said.ends_with(&want), "={filter}, {verb}: {said}");
            });
        }
    }
}

/// With a filter that lets it by, the mask alone hides it and its key shows it. What the
/// list does show isn't called hidden, a folder by its `/` too.
#[test]
fn what_a_filter_lets_by_is_as_with_none() {
    for (filter, to, how) in [
        ("*", "x.o", "is there, hidden (`o` shows it)"),
        ("^x", "x.o", "is there, hidden (`o` shows it)"),
        ("*/", "x.o", "is there, hidden (`o` shows it)"),
        ("*/", "old", "is there already"),
        ("old$", "old", "is there already"),
    ] {
        with_work(|app, work| {
            let from = work.join("notes");
            write(&from.join("a"), "mine");
            write(&work.join(to).join("notes/b"), "theirs");
            app.state.refresh_listing();
            typed(app, "=");
            typed(app, filter);
            enter(app);
            let said = said(app, ('M', &from, to));
            assert!(said.contains(how), "={filter}: {said}");
            if how.contains('`') {
                assert!(!lists(app, to), "={filter} to {to}");
                typed(app, "o");
            }
            assert!(lists(app, to), "={filter} to {to}");
        });
    }
}

/// A filter ends when the user goes to another folder.
#[test]
fn a_filter_is_asked_of_the_first_folder_alone() {
    with_work(|app, work| {
        let from = work.join("notes");
        write(&from.join("a"), "mine");
        write(&work.join("sub/x.o/notes/b"), "theirs");
        write(&work.with_file_name("beside").join("notes/b"), "theirs");
        app.state.refresh_listing();
        typed(app, "=sub");
        enter(app);
        let below = said(app, ('M', &from, "sub/x.o"));
        assert!(below.contains("hidden (`o` shows it)"), "{below}");
        let beside = said(app, ('M', &from, "../beside"));
        assert!(beside.contains("is there already"), "{beside}");
    });
}

/// The filter of the column that the user isn't in, whichever that is.
#[test]
fn the_other_columns_filter_is_said_to_be_its_own() {
    for (own, there, name) in [
        (Side::Left, Side::Right, "b"),
        (Side::Right, Side::Left, "a"),
    ] {
        for (to, how) in [("old", ""), ("x.o", " and a mask")] {
            with_work(|app, work| {
                let other = work.with_file_name("other");
                std::fs::create_dir_all(&other).unwrap();
                let (mine, theirs) = match own {
                    Side::Left => (work, &*other),
                    Side::Right => (&*other, work),
                };
                write(&mine.join("notes/a"), "mine");
                write(&theirs.join(to).join("notes/b"), "theirs");
                app.open_second_commander_at(&other);
                focus(app, there);
                app.state.refresh_listing();
                typed(app, "=zz");
                enter(app);
                focus(app, own);
                app.state.refresh_listing();
                let dest = theirs.join(to);
                let said = said(app, ('M', &mine.join("notes"), dest.to_str().unwrap()));
                let want = format!("is there, hidden by column {name}'s filter{how}, not empty");
                assert!(said.ends_with(&want), "{said}");
            });
        }
    }
}

/// Put `name` into `work` by the keys, those of the inventory's own view with `view`.
fn put(app: &mut App, work: &Path, name: &str, view: bool) -> String {
    let from = work.with_file_name("from").join(name);
    write(&from, "mine");
    let mut items = Inventory::load();
    items.yank(&from).unwrap();
    app.state.inventory = items;
    if view {
        typed(app, "i");
    }
    for effect in app.handle_key(key('p')).unwrap() {
        if let Effect::Inventory(op) = effect {
            app.file_inventory_outcome(run_inventory_op(op));
        }
    }
    app.apply_inventory_outcomes();
    app.flash_text().unwrap_or_default().to_owned()
}

/// `o` there turns the mask off unseen, as the list is still the inventory.
#[test]
fn no_key_is_named_in_the_inventorys_view() {
    with_work(|app, work| {
        write(&work.join("b.o"), "theirs");
        app.state.refresh_listing();
        let said = put(app, work, "b.o", true);
        let want = "not put: b.o already exists, hidden in the list by a mask";
        assert_eq!(said, want);
        app.handle_key(KeyEvent::from(KeyCode::Esc)).unwrap();
        assert!(!lists(app, "b.o"));
        typed(app, "o");
        assert!(lists(app, "b.o"));
    });
}

#[test]
fn a_put_names_the_filter() {
    for (name, how) in [
        ("b.o", ", hidden by the filter and a mask"),
        ("b.txt", ", hidden by the filter"),
        ("zz.txt", ""),
    ] {
        with_work(|app, work| {
            write(&work.join(name), "theirs");
            app.state.refresh_listing();
            typed(app, "=zz");
            enter(app);
            let said = put(app, work, name, false);
            assert_eq!(said, format!("not put: {name} already exists{how}"));
        });
    }
}

/// What lands once the user, or the other column, has gone to another view.
#[test]
fn no_key_is_named_in_another_view_than_the_list() {
    let views = [Action::ToggleInventoryView, Action::OpenGraveyardView];
    for (view, in_b) in views.iter().flat_map(|view| [(view, false), (view, true)]) {
        for (to, how) in [("x.o", ", hidden in "), ("old", " already, not empty")] {
            with_work(|app, work| {
                let other = work.with_file_name("other");
                std::fs::create_dir_all(&other).unwrap();
                app.open_second_commander_at(&other);
                focus(app, Side::Left);
                let theirs = if in_b { &*other } else { work };
                write(&work.join("notes/a"), "mine");
                write(&theirs.join(to).join("notes/b"), "theirs");
                app.state.refresh_listing();
                let dest = theirs.join(to);
                let asked = ('M', &*work.join("notes"), dest.to_str().unwrap());
                let said = said_after(app, asked, |app| {
                    focus(app, if in_b { Side::Right } else { Side::Left });
                    app.apply(view).unwrap();
                    focus(app, Side::Left);
                });
                let place = match (to, in_b) {
                    ("old", _) => "",
                    (_, false) => "the list by a mask, not empty",
                    (_, true) => "column b's list, not empty",
                };
                let want = format!("is there{how}{place}");
                assert!(said.ends_with(&want), "{view:?}, in b {in_b}: {said}");
            });
        }
    }
}

/// On a disk that takes the two for one.
#[cfg(target_os = "macos")]
#[test]
fn a_rename_that_only_changes_case_works() {
    for held in ["notes", "notes/in"] {
        with_work(|app, work| {
            write(&work.join(held), "mine");
            app.state.refresh_listing();
            let said = said(app, ('M', &work.join("notes"), "Notes"));
            assert!(said.starts_with("moved 1 item(s) to "), "{said}");
            assert!(lists(app, "Notes") && !lists(app, "notes"), "{said}");
            assert_eq!(std::fs::read(work.join(held)).unwrap(), b"mine");
        });
    }
}

/// The old name still leads to the file there, so a pick by it in the other column would
/// be worked on with no row that shows it.
#[cfg(target_os = "macos")]
#[test]
fn the_other_column_works_on_nothing_it_does_not_show() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        write(&work.join("z"), "z");
        app.open_second_commander_at(work);
        let other = app.state.col_mut(Side::Right);
        other.picks.insert(&work.join("notes"));
        focus(app, Side::Left);
        app.state.refresh_listing();
        let said = said(app, ('M', &work.join("notes"), "Notes"));
        assert!(said.starts_with("moved 1 item(s) to "), "{said}");
        focus(app, Side::Right);
        app.state.refresh_listing();
        typed(app, "G");
        for at in app.state.selection_paths() {
            let mut rows = app.state.cur().rows.iter();
            assert!(rows.any(|row| row.path == at), "b works on {at:?}");
        }
    });
}

/// Column b lists `work` too, with `picked` picked in it and `meanwhile` done there, as
/// column a moves `picked` to `dest`. What b has picked then, by name, once it has worked
/// out its rows and once it has read its folder again.
fn picked_in_b(picked: &[&str], dest: &str, meanwhile: impl FnOnce(&mut App)) -> Vec<String> {
    let mut left = Vec::new();
    with_work(|app, work| {
        for name in picked.iter().chain(&["z"]) {
            write(&work.join(name), name);
        }
        write(&work.join("old/in"), "in");
        app.open_second_commander_at(work);
        focus(app, Side::Right);
        app.state.refresh_listing();
        meanwhile(app);
        for name in picked {
            app.state.cur_mut().picks.insert(&work.join(name));
        }
        app.state.rebuild_rows();
        focus(app, Side::Left);
        for name in picked {
            app.state.cur_mut().picks.insert(&work.join(name));
        }
        let said = said(app, ('M', &work.join(picked[0]), dest));
        assert!(!said.starts_with("error"), "{said}");
        focus(app, Side::Right);
        for read in [false, true] {
            if read {
                app.state.refresh_listing();
            }
            let col = app.state.cur();
            for pick in col.picks.iter() {
                let shown = col.rows.iter().any(|row| row.path == *pick);
                assert!(shown, "{dest}, read {read}: {pick:?}");
            }
        }
        let picks = app.state.cur().picks.sorted();
        let name = |at: &std::path::PathBuf| at.strip_prefix(work).unwrap().display().to_string();
        left = picks.iter().map(name).collect();
    });
    left
}

#[test]
fn a_pick_in_the_other_column_follows_what_was_moved_while_it_shows() {
    assert_eq!(picked_in_b(&["notes"], "new", |_| {}), ["new"]);
    assert_eq!(picked_in_b(&["notes"], "../work/new", |_| {}), ["new"]);
    let each = picked_in_b(&["m", "notes"], "%.bak", |_| {});
    assert_eq!(each, ["m.bak", "notes.bak"]);
    let only_picks = |app: &mut App| app.state.cur_mut().temp_filter = Some("!".into());
    assert_eq!(picked_in_b(&["notes"], "new", only_picks), ["new"]);
    // Gone to another folder, hidden by a mask and left out by a filter.
    let none: [&str; 0] = [];
    assert_eq!(picked_in_b(&["notes"], "old", |_| {}), none);
    assert_eq!(picked_in_b(&["notes"], "new.o", |_| {}), none);
    let filter = |app: &mut App| app.state.cur_mut().temp_filter = Some("^notes".into());
    assert_eq!(picked_in_b(&["notes"], "new", filter), none);
    assert_eq!(picked_in_b(&["notes"], "notes2", filter), ["notes2"]);
}

/// The watcher may have had the other column read before what the move did is told.
#[test]
fn a_column_read_again_before_the_move_lands_lists_it_once() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        app.open_second_commander_at(work);
        let [notes, new] = ["notes", "new"].map(|name| work.join(name));
        app.state.col_mut(Side::Right).picks.insert(&notes);
        focus(app, Side::Left);
        said_after(app, ('M', &notes, "new"), |app| {
            let read = crate::fs::Listing::read(work).unwrap();
            app.state.install_relisted(Side::Right, read);
        });
        let col = app.state.col(Side::Right);
        assert_eq!(col.picks.sorted(), std::slice::from_ref(&new));
        assert_eq!(col.rows.iter().filter(|row| row.path == new).count(), 1);
    });
}

/// The list has a file by the new name still, which went since it was read.
#[test]
fn a_move_to_the_name_of_one_that_went_is_listed_once() {
    with_work(|app, work| {
        let [notes, new] = ["notes", "new"].map(|name| work.join(name));
        write(&notes, "mine");
        write(&new, "theirs");
        app.open_second_commander_at(work);
        app.state.col_mut(Side::Right).picks.insert(&notes);
        focus(app, Side::Left);
        std::fs::remove_file(&new).unwrap();
        said(app, ('M', &notes, "new"));
        let col = app.state.col(Side::Right);
        assert_eq!(col.picks.sorted(), std::slice::from_ref(&new));
        assert_eq!(col.rows.iter().filter(|row| row.path == new).count(), 1);
    });
}

/// Git still has it by its old name.
#[cfg(target_os = "macos")]
#[test]
fn a_tracked_file_keeps_its_marker_as_the_case_of_its_name_changes() {
    use crate::git::test_support::run_git;
    with_work(|app, work| {
        write(&work.join("notes"), "one");
        run_git(work, &["init", "-q", "--initial-branch=main"]);
        run_git(work, &["add", "notes"]);
        run_git(work, &["commit", "-q", "-m", "c1"]);
        write(&work.join("notes"), "one, two");
        app.state.chdir(work).unwrap();
        let marked = |app: &App, name: &str| app.state.cur().git.files.contains_key(name);
        assert!(marked(app, "notes"));
        app.state.cur_mut().git_cache.last_git_invalidation = None;
        let said = said(app, ('M', &work.join("notes"), "Notes"));
        assert!(said.starts_with("moved 1 item(s) to "), "{said}");
        assert!(lists(app, "Notes") && marked(app, "Notes"));
    });
}

/// With the inventory in place of its list: that is there again after it.
#[test]
fn a_pick_beneath_the_inventory_follows_too() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        app.open_second_commander_at(work);
        app.state
            .col_mut(Side::Right)
            .picks
            .insert(&work.join("notes"));
        app.state.col_mut(Side::Right).view = View::Inventory;
        focus(app, Side::Left);
        said(app, ('M', &work.join("notes"), "new"));
        let picks = app.state.col(Side::Right).picks.sorted();
        assert_eq!(picks, [work.join("new")]);
    });
}

#[test]
fn a_pick_in_another_project_follows_what_was_moved() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        write(&work.join("gone"), "mine");
        write(&work.join("old/in"), "in");
        let other = app.add_test_project(work);
        let picks = [work.join("gone"), work.join("notes")];
        app.as_project(other, |app| {
            for pick in &picks {
                app.state.cur_mut().picks.insert(pick);
            }
        });
        said(app, ('M', &picks[1], "new"));
        said(app, ('M', &picks[0], "old"));
        let left = app.as_project(other, |app| app.state.cur().picks.sorted());
        assert_eq!(left, [work.join("new")]);
    });
}

/// What was refused is where it was, and is picked there still.
#[test]
fn a_pick_of_what_was_not_moved_stays() {
    with_work(|app, work| {
        write(&work.join("notes"), "mine");
        write(&work.join("taken"), "theirs");
        app.open_second_commander_at(work);
        let notes = work.join("notes");
        app.state.col_mut(Side::Right).picks.insert(&notes);
        focus(app, Side::Left);
        let said = said(app, ('M', &notes, "taken"));
        assert!(said.starts_with("error: "), "{said}");
        assert_eq!(app.state.col(Side::Right).picks.sorted(), [notes]);
    });
}

/// `p` of `a.txt` where the list has `A.TXT`.
#[cfg(target_os = "macos")]
#[test]
fn a_put_says_the_name_that_is_in_the_list() {
    with_work(|app, work| {
        write(&work.join("A.TXT"), "theirs");
        app.state.refresh_listing();
        let said = put(app, work, "a.txt", false);
        assert_eq!(said, "not put: A.TXT already exists");
    });
}

/// One skipped for a name in another case, which the list may leave out.
#[cfg(target_os = "macos")]
#[test]
fn one_skipped_for_a_hidden_name_says_what_hides_that() {
    for (verb, did) in [('M', "moved"), ('c', "copied")] {
        for (filter, name, there, how) in [
            ("X", "x.o", "X.o", ", hidden (`o` shows it)"),
            ("X", "x.txt", "X.txt", ""),
            ("zz", "x.o", "X.o", ", hidden by the filter and a mask"),
        ] {
            with_work(|app, work| {
                let from = work.join("up").join(name);
                write(&from, "mine");
                let sub = work.join("sub");
                write(&sub.join(there), "theirs");
                app.open_second_commander_at(&sub);
                focus(app, Side::Right);
                app.state.refresh_listing();
                typed(app, "=");
                typed(app, filter);
                enter(app);
                let said = said(app, (verb, &from, sub.to_str().unwrap()));
                assert!(said.contains(&format!("1 not {did}: ")), "{said}");
                let want = format!("({there} is in its place{how})");
                assert!(said.contains(&want), "{said}");
            });
        }
    }
}

/// The line has room for the key, and the event log for the whole path.
#[cfg(target_os = "macos")]
#[test]
fn the_key_for_one_skipped_is_on_the_line() {
    with_work(|app, work| {
        let long = "n".repeat(60);
        let from = work.join(&long).join("x.o");
        write(&from, "mine");
        write(&work.join("sub/X.o"), "theirs");
        app.state.refresh_listing();
        let said = said(app, ('M', &from, "sub"));
        let key = "(`o` shows it)";
        let ends = said.find(key).unwrap_or_else(|| panic!("{said}")) + key.len();
        assert!(said[..ends].chars().count() <= 80, "{said}");
        app.settle_events();
        let whole = format!("{long}/x.o (X.o is in its place, hidden {key})");
        let mut events = app.state.events.iter();
        assert!(events.any(|e| e.text.contains(&whole)), "{said}");
    });
}
