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
    let rows = cells.chunks(80).map(|row| row.concat());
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
