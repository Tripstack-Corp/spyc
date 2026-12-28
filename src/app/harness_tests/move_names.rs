//! A `c`, an `M` or a `p` that is refused says what is in the way, on a screen of 80
//! columns, and which key shows it when the list leaves it out (#2775).

use super::*;
use crate::app::inventory_ops::{InventoryOp, run_inventory_op};
use crate::state::inventory::Inventory;
use std::path::Path;

/// An app in `work` below a temp folder, with the user's `bindings`. The folder is
/// deep, as a user's is.
fn with_work(bindings: &[&str], check: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let work = std::fs::canonicalize(tmp.path()).unwrap();
        let work = work.join("a-folder-with-a-long-name/and-one-more/work");
        std::fs::create_dir_all(&work).unwrap();
        let mut app = App::test_app(work.clone());
        let bound = bindings.iter();
        let bound = bound.map(|line| crate::config::dsl::parse(line).unwrap().unwrap());
        app.state.active_project_mut().user_keymap =
            crate::keymap::user::UserKeymap::from_bindings(bound.collect());
        check(&mut app, &work);
    });
}

fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, text).unwrap();
}

/// The row of an 80-column screen with the message on it.
fn said(app: &mut App) -> String {
    app.view.term_size = (80, 24);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let cells: Vec<&str> = (terminal.backend().buffer().content().iter())
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    let rows = cells.chunks(80).map(<[&str]>::concat);
    let mut rows = rows.filter(|row| row.contains("error: ") || row.contains("not put"));
    let row = rows
        .next()
        .unwrap_or_else(|| panic!("{:?}", app.flash_text()));
    row.trim_end().to_owned()
}

/// Press `verb` with the cursor on `name`, type `dest`, and see what it says.
fn asked(app: &mut App, verb: char, name: &str, dest: &str) -> String {
    app.state.refresh_listing();
    let mut rows = app.state.cur().rows.iter();
    let at = rows.position(|row| row.path.ends_with(name));
    app.state.cur_mut().cursor.index = at.unwrap_or_else(|| panic!("no {name} in the list"));
    app.handle_key(key(verb)).unwrap();
    for c in dest.chars() {
        app.handle_key(key(c)).unwrap();
    }
    let effects = app.handle_key(KeyEvent::from(KeyCode::Enter)).unwrap();
    let mut ops = effects.into_iter().filter_map(|effect| match effect {
        Effect::FileOp(op) => Some(op),
        _ => None,
    });
    let done = crate::app::file_ops::run_file_op(ops.next().expect("a file operation"));
    app.runtime.file_results.land((app.state.active, done));
    app.apply_file_outcomes();
    said(app)
}

/// The owner's case: a folder moved to a name the list hides, which is a folder that
/// has one of the source's name.
#[test]
fn a_move_into_a_hidden_folder_names_what_is_in_the_way_and_the_key_that_shows_it() {
    with_work(&[], |app, work| {
        write(&work.join("notes/a"), "mine");
        write(&work.join("notes.o/notes/b"), "theirs");
        let said = asked(app, 'M', "notes", "notes.o");
        let want = "error: not moved: 'notes.o/notes' is there, hidden (`o` shows it), not empty";
        assert_eq!(said.trim(), want);
        assert!(work.join("notes/a").exists() && work.join("notes.o/notes/b").exists());
    });
}

/// What the list shows isn't called hidden, whichever way it came to show it.
#[test]
fn what_the_list_shows_isnt_called_hidden() {
    with_work(&[], |app, work| {
        write(&work.join("notes/a"), "mine");
        write(&work.join("old/notes/b"), "theirs");
        write(&work.join("old.o/notes/b"), "theirs");
        let want = |to: &str| format!("error: not moved: '{to}/notes' is there already, not empty");
        assert_eq!(asked(app, 'M', "notes", "old").trim(), want("old"));
        app.handle_key(key('o')).unwrap();
        assert_eq!(asked(app, 'M', "notes", "old.o").trim(), want("old.o"));
    });
}

/// `a` shows the dotfiles, and `.git` is hidden by both masks.
#[test]
fn each_mask_that_hides_it_has_its_key_named() {
    with_work(&[], |app, work| {
        write(&work.join("notes/a"), "mine");
        for (to, how) in [(".old", "`a` shows"), (".git", "`a` and `o` show")] {
            write(&work.join(to).join("notes/b"), "theirs");
            let said = asked(app, 'M', "notes", to);
            let want = format!("'{to}/notes' is there, hidden ({how} it)");
            assert!(said.contains(&want), "{said}");
        }
    });
}

/// By the user's own binding, in both ways to write it, and by none where the key was
/// given to something else.
#[test]
fn the_key_is_the_users_own() {
    for (bindings, how) in [
        (&["map z ignoretoggle =2"][..], "hidden (`z` shows it)"),
        (&["map z toggle_mask =2"], "hidden (`z` shows it)"),
        (&["map o quit"], "hidden by a mask"),
        (&["map o ignoretoggle =2"], "hidden (`o` shows it)"),
        (&["map z ignoretoggle =1"], "hidden (`o` shows it)"),
    ] {
        with_work(bindings, |app, work| {
            write(&work.join("notes/a"), "mine");
            write(&work.join("notes.o/notes/b"), "theirs");
            let said = asked(app, 'M', "notes", "notes.o");
            assert!(said.contains(how), "{bindings:?}: {said}");
        });
    }
}

/// A file onto a folder and a folder onto a file, both ways to bring them, and a file's
/// own name typed.
#[test]
fn a_copy_and_a_move_say_what_kind_of_thing_is_in_the_way() {
    for (verb, did) in [('c', "copied"), ('M', "moved")] {
        with_work(&[], |app, work| {
            write(&work.join("notes/a"), "mine");
            write(&work.join("b.txt"), "mine");
            write(&work.join("to.o/b.txt/x"), "theirs");
            write(&work.join("to.o/notes"), "theirs");
            write(&work.join("b.o"), "theirs");
            for (name, dest, at, kind) in [
                ("b.txt", "to.o", "to.o/b.txt", ", a folder"),
                ("notes", "to.o", "to.o/notes", ", not a folder"),
                ("b.txt", "b.o", "b.o", ""),
            ] {
                let said = asked(app, verb, name, dest);
                let want = format!("not {did}: '{at}' is there, hidden (`o` shows it){kind}");
                assert_eq!(said.trim(), format!("error: {want}"));
            }
        });
    }
}

/// Several picked, typed onto a file.
#[test]
fn several_onto_a_hidden_file_say_so() {
    with_work(&[], |app, work| {
        for name in ["a.txt", "b.txt", "all.o"] {
            write(&work.join(name), name);
        }
        app.state.refresh_listing();
        for name in ["a.txt", "b.txt"] {
            app.state.cur_mut().picks.insert(&work.join(name));
        }
        let said = asked(app, 'M', "a.txt", "all.o");
        let want = "error: not moved: 'all.o' is there, hidden (`o` shows it), not a folder";
        assert_eq!(said.trim(), want);
    });
}

/// In a folder the column doesn't show, what is in the way is hidden once the user goes
/// there. The key is on the screen whatever the names' length.
#[test]
fn the_key_fits_the_line_wherever_it_is() {
    with_work(&[], |app, work| {
        let long = "a-name-that-is-as-long-as-some-are-and-longer";
        write(&work.join(long).join("a"), "mine");
        let there = work.with_file_name("beside").join(format!("{long}.o"));
        write(&there.join(long).join("b"), "theirs");
        let said = asked(app, 'M', long, &format!("../beside/{long}.o"));
        assert!(said.contains("is there, hidden (`o` shows it)"), "{said}");
        assert!(said.contains("and-longer' is there"), "{said}");
    });
}

/// Way up is no dotfile.
#[test]
fn the_folder_above_isnt_called_hidden() {
    with_work(&[], |app, work| {
        write(&work.join("notes/a"), "mine");
        write(&work.with_file_name("beside").join("notes/b"), "theirs");
        let said = asked(app, 'M', "notes", "../beside");
        assert!(said.contains("beside/notes' is there already"), "{said}");
        assert!(!said.contains("hidden"), "{said}");
    });
}

/// What `p` says of `name`, which is in the inventory and in `work`.
fn put(app: &mut App, work: &Path, name: &str) -> String {
    let from = work.with_file_name("from").join(name);
    write(&from, "mine");
    write(&work.join(name), "theirs");
    let mut items = Inventory::load();
    items.yank(&from).unwrap();
    let put = InventoryOp::put(work.to_path_buf(), items.selected_ids());
    app.file_inventory_outcome(run_inventory_op(put));
    app.apply_inventory_outcomes();
    said(app)
}

#[test]
fn a_put_names_the_key_that_shows_what_is_in_the_way() {
    let long = format!("{}.o", "n".repeat(90));
    for (name, want) in [
        ("b.o", "not put: b.o already exists, hidden (`o` shows it)"),
        ("b.txt", "not put: b.txt already exists"),
        (&long, "n.o already exists, hidden (`o` shows it)"),
    ] {
        with_work(&[], |app, work| {
            let said = put(app, work, name);
            assert!(said.trim().ends_with(want), "{said}");
        });
    }
}

/// What the lists show, column `a` first.
fn listed(app: &App) -> Vec<Vec<String>> {
    let columns = app.state.active_sides().map(|side| app.state.col(side));
    columns
        .map(|col| col.rows.iter().map(|row| row.display.clone()).collect())
        .collect()
}

fn focus(app: &mut App, side: state::Side) {
    app.state
        .active_project_mut()
        .vsplit
        .as_mut()
        .unwrap()
        .focus = side;
}

/// With two columns `o` acts on the one with the keyboard. What the other hides is said
/// to be hidden there, whichever of them it is and whatever the first one shows.
#[test]
fn what_the_other_column_hides_is_said_to_be_hidden_there() {
    for (from, to, name) in [
        (state::Side::Left, state::Side::Right, "b"),
        (state::Side::Right, state::Side::Left, "a"),
    ] {
        for shows_its_own in [false, true] {
            with_work(&[], |app, work| {
                let other = work.with_file_name("other");
                let (mine, theirs) = match from {
                    state::Side::Left => (work, &*other),
                    state::Side::Right => (&*other, work),
                };
                write(&mine.join("notes/a"), "mine");
                write(&mine.join("own.o"), "mine");
                write(&theirs.join("x.o/notes/b"), "theirs");
                app.open_second_commander_at(&other);
                focus(app, from);
                if shows_its_own {
                    app.handle_key(key('o')).unwrap();
                }
                let dest = format!("../{}/x.o", theirs.file_name().unwrap().display());
                let said = asked(app, 'M', "notes", &dest);
                let want = format!("/x.o/notes' is there, hidden in column {name} (`o` there)");
                assert!(said.contains(&want), "{said}");

                // The key does there what is said of it.
                let nth = usize::from(to == state::Side::Right);
                focus(app, to);
                app.state.refresh_listing();
                assert!(!listed(app)[nth].iter().any(|row| row.starts_with("x.o")));
                app.handle_key(key('o')).unwrap();
                let rows = listed(app);
                assert!(
                    rows[nth].iter().any(|row| row.starts_with("x.o")),
                    "{rows:?}"
                );
            });
        }
    }
}

/// The folder both columns are in is the user's own column's.
#[test]
fn what_both_columns_hide_has_the_key_of_the_one_with_the_keyboard() {
    with_work(&[], |app, work| {
        write(&work.join("notes/a"), "mine");
        write(&work.join("notes.o/notes/b"), "theirs");
        app.open_second_commander_at(work);
        for side in [state::Side::Left, state::Side::Right] {
            focus(app, side);
            let said = asked(app, 'M', "notes", "notes.o");
            assert!(said.contains("is there, hidden (`o` shows it)"), "{said}");
        }
    });
}

/// A put lands in the column it was asked in, though the keyboard went to the other,
/// which hides nothing.
#[test]
fn a_put_looks_at_the_column_it_was_put_into() {
    with_work(&[], |app, work| {
        let other = work.with_file_name("other");
        std::fs::create_dir_all(&other).unwrap();
        app.open_second_commander_at(&other);
        focus(app, state::Side::Right);
        app.handle_key(key('o')).unwrap();
        let said = put(app, work, "b.o");
        let want = "not put: b.o already exists, hidden in column a (`o` there)";
        assert_eq!(said.trim(), want);
    });
}

/// The path gives way to the keys, not they to it.
#[test]
fn every_key_is_whole_on_the_line() {
    let long = "n".repeat(90);
    for (bindings, to, how) in [
        (&[][..], ".git", "hidden (`a` and `o` show it)"),
        (
            &["map <F12> ignoretoggle =2"],
            "x.o",
            "hidden (`<F12>` shows it)",
        ),
    ] {
        for verb in ['c', 'M'] {
            with_work(bindings, |app, work| {
                write(&work.join(&long).join("a"), "mine");
                write(&work.join(to).join(&long).join("b"), "theirs");
                if verb == 'c' {
                    std::fs::remove_dir_all(work.join(to).join(&long)).unwrap();
                    write(&work.join(to).join(&long), "theirs");
                }
                let said = asked(app, verb, &long, to);
                assert!(said.contains(&format!("nnn' is there, {how}")), "{said}");
            });
        }
    }
    for (name, how) in [
        (format!("{long}.pyc"), "hidden (`o` shows it)"),
        (format!(".{long}.o"), "hidden (`a` and `o` show it)"),
    ] {
        with_work(&[], |app, work| {
            let said = put(app, work, &name);
            assert!(
                said.trim().ends_with(&format!("already exists, {how}")),
                "{said}"
            );
        });
    }
}

/// The other column's too, both keys of it.
#[test]
fn both_keys_of_the_other_column_are_whole_on_the_line() {
    with_work(&[], |app, work| {
        let other = work.with_file_name("other");
        write(&work.join("notes"), "mine");
        write(&other.join(".git/notes/b"), "theirs");
        app.open_second_commander_at(&other);
        focus(app, state::Side::Left);
        let said = asked(app, 'c', "notes", "../other/.git");
        let want = "/notes' is there, hidden in column b (`a` and `o` there)";
        assert!(said.contains(want), "{said}");
    });
}

#[test]
fn the_event_log_has_the_whole_path() {
    with_work(&[], |app, work| {
        let long = "n".repeat(120);
        write(&work.join(&long).join("a"), "mine");
        write(&work.join("x.o").join(&long).join("b"), "theirs");
        let _ = asked(app, 'M', &long, "x.o");
        app.settle_events();
        let events: Vec<_> = app.state.events.iter().map(|e| e.text.clone()).collect();
        let want = format!("not moved: 'x.o/{long}' is there, hidden (`o` shows it), not empty");
        assert!(events.contains(&want), "{events:#?}");
    });
}

/// `.x` is hidden by one mask, and `y.o` in it by the other.
#[test]
fn each_folder_on_the_way_has_its_key_named() {
    with_work(&[], |app, work| {
        write(&work.join("notes/a"), "mine");
        write(&work.join(".x/y.o/notes/b"), "theirs");
        let said = asked(app, 'M', "notes", ".x/y.o");
        let want = "'.x/y.o/notes' is there, hidden (`a` and `o` show it)";
        assert!(said.contains(want), "{said}");
    });
}

/// An item's name may be in another case than that of what is there.
#[test]
fn a_put_over_a_name_in_another_case_says_the_one_in_the_list() {
    with_work(&[], |app, work| {
        write(&work.join("b.o"), "theirs");
        if !work.join("B.O").exists() {
            // This disk has them for two names: nothing is in the way.
            return;
        }
        let said = put(app, work, "B.O");
        let want = "not put: b.o already exists, hidden (`o` shows it)";
        assert_eq!(said.trim(), want);
    });
}

/// A mask is asked about the name in the list, not the one typed.
#[test]
fn a_name_typed_in_another_case_is_the_one_in_the_list() {
    for (there, typed, how) in [
        ("old.o", "OLD.O", "hidden (`o` shows it)"),
        ("OLD.O", "old.o", "is there already"),
    ] {
        with_work(&[], |app, work| {
            write(&work.join("notes/a"), "mine");
            write(&work.join(there).join("notes/b"), "theirs");
            if !work.join(typed).exists() {
                // This disk has them for two names: nothing is in the way.
                return;
            }
            let said = asked(app, 'M', "notes", typed);
            assert!(
                said.contains(&format!("'{there}/notes' is there")),
                "{said}"
            );
            assert!(said.contains(how), "{said}");
        });
    }
}
