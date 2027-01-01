//! What a copy, a move, a removal or a restore says and leaves picked: the context file
//! has the picks as they are (#2703), a refusal names what is in the way and the key that
//! shows it, and the prompt says which folder it goes into (#2775).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::app::file_ops::run_file_op;
use crate::app::graveyard_ops::{GraveyardOp, RestoredBy, run_graveyard_op};
use crate::app::landing::tests::with_no_threads;
use crate::state::graveyard::Graveyard;

fn with_work(check: impl FnOnce(&mut App, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let work = std::fs::canonicalize(tmp.path()).unwrap().join("work");
        std::fs::create_dir(&work).unwrap();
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

/// The rows of a screen of 80 columns.
fn screen(app: &mut App) -> Vec<String> {
    app.view.term_size = (80, 24);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    let cells: Vec<&str> = (terminal.backend().buffer().content().iter())
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    let rows = cells.chunks(80).map(<[&str]>::concat);
    rows.map(|row| row.trim_end().to_owned()).collect()
}

/// Which files the context file says are picked.
fn picks_in_context(app: &App) -> Vec<String> {
    let text = std::fs::read_to_string(&app.view.project().context_path).unwrap();
    let context: serde_json::Value = serde_json::from_str(&text).unwrap();
    let mut names: Vec<_> = (context["picks"].as_array().unwrap().iter())
        .map(|at| PathBuf::from(at.as_str().unwrap()))
        .map(|at| at.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The picks go as a removal starts and come back as it fails, both with no key pressed:
/// each time the loop writes what is so.
#[test]
fn the_context_file_follows_picks_that_no_key_changed() {
    with_work(|app, work| {
        let files: Vec<PathBuf> = ["a", "b"].map(|name| work.join(name)).to_vec();
        for file in &files {
            write(file, "x");
            app.state.cur_mut().picks.insert(file);
        }
        app.state.refresh_listing();
        let mut ctx = RunCtx::for_test();
        let start = ctx.last_context_write;
        let mut written_at = |app: &mut App, seconds| {
            app.maybe_write_context(start + Duration::from_secs(seconds), &mut ctx);
            picks_in_context(app)
        };
        app.view.project_mut().context_dirty = true;
        assert_eq!(written_at(app, 1), ["a", "b"], "premise");

        let side = app.state.focused_side();
        app.state.will_remove(side, &files);
        assert_eq!(written_at(app, 2), [] as [&str; 0], "they are worked on");

        with_no_threads(|| app.spawn_graveyard_op(GraveyardOp::Archive { paths: files }));
        app.apply_graveyard_outcomes();
        assert_eq!(app.state.cur().picks.len(), 2, "premise");
        assert_eq!(written_at(app, 3), ["a", "b"], "they are picked again");
    });
}

/// What is said on the screen once `file` was removed, `meanwhile` something came in its
/// place, and it is brought back.
fn undone(app: &mut App, file: &Path, by: RestoredBy, meanwhile: impl FnOnce()) -> String {
    let entry = Graveyard::write_entry(file).unwrap();
    meanwhile();
    let op = GraveyardOp::Restore {
        entry: Box::new(entry),
        dest: file.parent().unwrap().to_path_buf(),
        by,
    };
    app.state.refresh_listing();
    app.file_graveyard_outcome(run_graveyard_op(op));
    app.apply_graveyard_outcomes();
    let rows = screen(app);
    let said = rows
        .iter()
        .rev()
        .find(|row| row.contains("undo: ") || row.contains("restore"));
    said.unwrap_or_else(|| panic!("{:?}", app.flash_text()))
        .clone()
}

const EACH: [RestoredBy; 3] = [RestoredBy::Undo, RestoredBy::ToOriginal, RestoredBy::ToCwd];

#[test]
fn a_refused_restore_names_the_key_that_shows_what_is_in_the_way() {
    for by in EACH {
        for (name, how) in [
            ("b.o", "already exists, hidden (`o` shows it)"),
            (".b", "already exists, hidden (`a` shows it)"),
        ] {
            with_work(|app, work| {
                let file = work.join(name);
                write(&file, "old");
                let said = undone(app, &file, by, || write(&file, "newer"));
                assert!(said.contains(&format!("{name} {how}")), "{by:?}: {said}");
                assert_eq!(std::fs::read_to_string(&file).unwrap(), "newer");
            });
        }
    }
}

/// The key is on a line of 80 columns however long the path is, which the event log has.
#[test]
fn the_key_for_a_refused_restore_is_on_the_line() {
    for by in EACH {
        with_work(|app, work| {
            let file = work.join(format!("{}.o", "n".repeat(90)));
            write(&file, "old");
            let said = undone(app, &file, by, || write(&file, "newer"));
            assert!(said.contains("hidden (`o` shows it)"), "{by:?}: {said}");
            app.settle_events();
            let whole = file.file_name().unwrap().to_string_lossy().into_owned();
            let mut events = app.state.events.iter();
            assert!(events.any(|e| e.text.contains(&whole)), "{by:?}");
        });
    }
}

#[test]
fn what_the_list_shows_isnt_called_hidden_by_a_restore() {
    for by in EACH {
        with_work(|app, work| {
            let file = work.join("b.txt");
            write(&file, "old");
            undone(app, &file, by, || write(&file, "newer"));
            let said = app.flash_text().unwrap();
            assert!(said.contains("b.txt already exists"), "{by:?}: {said}");
            assert!(!said.contains("hidden"), "{by:?}: {said}");
        });
    }
}

/// Why comes after the path, which a folder's own makes longer than the line.
#[test]
fn why_a_restore_is_refused_is_on_the_line() {
    for by in EACH {
        with_work(|app, work| {
            let deep = work.join("a-folder-with-a-long-name/and-one-more/and-another-in-that");
            let file = deep.join("b.txt");
            write(&file, "old");
            app.state.cur_mut().listing.dir = deep;
            let said = undone(app, &file, by, || write(&file, "newer"));
            assert!(said.contains(": b.txt already exists"), "{by:?}: {said}");
        });
    }
}

/// The folder it was in is a file now: which, the system's own words don't say.
#[test]
fn a_restore_to_a_folder_that_cant_be_made_names_it() {
    with_work(|app, work| {
        let file = work.join("was/b.txt");
        write(&file, "old");
        undone(app, &file, RestoredBy::Undo, || {
            std::fs::remove_dir_all(work.join("was")).unwrap();
            write(&work.join("was"), "a file");
        });
        let said = app.flash_text().unwrap();
        assert!(said.contains("'was' isn't a folder"), "{said}");
    });
}

/// `f.o/new`, with `f.o` a file that the list hides.
#[test]
fn a_file_in_the_way_there_is_named_with_the_key_that_shows_it() {
    for (verb, did) in [('M', "moved"), ('c', "copied")] {
        for from in ["a.txt", "folder"] {
            with_work(|app, work| {
                write(&work.join("a.txt"), "x");
                write(&work.join("folder/in"), "x");
                write(&work.join("f.o"), "a file");
                app.state.refresh_listing();
                app.state.cur_mut().picks.insert(&work.join(from));
                typed(app, &format!("{verb}f.o/new"));
                let effects = app.handle_key(KeyEvent::from(KeyCode::Enter)).unwrap();
                let mut ops = effects.into_iter().filter_map(|effect| match effect {
                    Effect::FileOp(op) => Some(op),
                    _ => None,
                });
                let done = run_file_op(ops.next().expect("a file operation"));
                app.runtime.file_results.land((app.state.active, done));
                app.apply_file_outcomes();
                let said = app.flash_text().unwrap_or_default().to_owned();
                let want = format!("not {did}: 'f.o' is there, hidden (`o` shows it)");
                assert!(said.contains(&want), "{verb} {from}: {said}");
                assert!(work.join(from).exists());
            });
        }
    }
}

/// The row of the prompt once `keys` are pressed with the cursor on `on`.
fn prompt_row(app: &mut App, on: &str, keys: &str) -> String {
    app.state.refresh_listing();
    let mut rows = app.state.cur().rows.iter();
    let at = rows.position(|row| row.path.ends_with(on));
    app.state.cur_mut().cursor.index = at.unwrap_or_else(|| panic!("no {on} in the list"));
    typed(app, keys);
    let asks = |row: &String| row.contains("move to: ") || row.contains("copy to: ");
    screen(app).into_iter().find(asks).expect("the prompt")
}

/// A folder that the list hides too: at the prompt the user can still go back.
#[test]
fn the_prompt_says_which_folder_there_it_goes_into() {
    for (keys, into) in [
        ("Mconf.o", Some("into conf.o/")),
        ("cconf.o", Some("into conf.o/")),
        ("M%.o", Some("into conf.o/")),
        ("M./conf.o/", Some("into conf.o/")),
        ("M", None),
        ("Mconf.", None),
        ("Ma.txt", None),
        ("Mconf.o/new", None),
        // Onto itself, which is refused.
        ("Mconf", None),
    ] {
        with_work(|app, work| {
            for name in ["conf/a", "conf.o/conf/b", "a.txt"] {
                write(&work.join(name), "x");
            }
            let row = prompt_row(app, "conf", keys);
            match into {
                Some(into) => assert!(row.ends_with(into), "{keys}: {row}"),
                None => assert!(!row.contains("into"), "{keys}: {row}"),
            }
        });
    }
}

/// The other column's folders are known too, and one that neither lists isn't looked for.
#[test]
fn the_prompt_goes_by_the_lists_alone() {
    for (dest, into) in [
        ("../other/there", Some("into there/")),
        ("../third/unlisted", None),
    ] {
        with_work(|app, work| {
            write(&work.join("a.txt"), "x");
            write(&work.with_file_name("other").join("there/x"), "x");
            write(&work.with_file_name("third").join("unlisted/x"), "x");
            app.open_second_commander_at(&work.with_file_name("other"));
            let split = app.state.active_project_mut().vsplit.as_mut();
            split.unwrap().focus = state::Side::Left;
            let row = prompt_row(app, "a.txt", &format!("M{dest}"));
            match into {
                Some(into) => assert!(row.ends_with(into), "{row}"),
                None => assert!(!row.contains("into"), "{row}"),
            }
        });
    }
}
