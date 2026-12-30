//! While spyc asks whether to delete, the rows that would go are drawn in the
//! warning colour: from the frame that asks to the one after the answer.

use super::*;
use crate::app::archive_ops::ArchiveOutcome;
use crate::app::state::Side;

/// The rows drawn in the warning colour, top to bottom and left to right.
fn warned(on: &mut Loop) -> Vec<String> {
    on.app.view.term_size = (100, 32);
    let warning = on.app.view.theme.delete_warning;
    let buf = super::super::clicks::drawn(&mut on.app);
    let mut rows = Vec::new();
    for y in 0..buf.area.height {
        let mut run = String::new();
        for x in 0..=buf.area.width {
            match buf.cell((x, y)) {
                Some(cell) if cell.bg == warning => run.push_str(cell.symbol()),
                _ if run.is_empty() => {}
                _ => rows.push(std::mem::take(&mut run).trim().to_owned()),
            }
        }
    }
    rows
}

/// As the loop does: a frame before the keys and one after each.
fn typed(on: &mut Loop, keys: &str) -> Vec<String> {
    warned(on);
    let mut rows = Vec::new();
    for key in keys.chars() {
        on.press(KeyCode::Char(key));
        rows = warned(on);
    }
    rows
}

#[test]
fn the_rows_a_delete_asks_about_are_marked_as_it_asks() {
    for (keys, rows) in [
        ("dd", &["sub/"][..]),
        ("R", &["sub/"]),
        ("2dd", &["sub/", "z.txt"]),
    ] {
        with_loop(|on| assert_eq!(typed(on, keys), rows, "{keys}"));
    }
}

/// `z.txt` picked, the cursor on `sub`: the row that goes isn't the cursor's.
#[test]
fn a_picked_row_away_from_the_cursor_is_marked() {
    with_loop(|on| {
        let picked = on.here.join("z.txt");
        on.app.state.cur_mut().picks.insert(&picked);
        on.app.state.refresh_listing();
        let marked = typed(on, "dd");
        assert_eq!(marked.len(), 1, "{marked:?}");
        assert!(marked[0].contains("z.txt"), "{marked:?}");
    });
}

/// Whatever built the rows anew meanwhile.
#[test]
fn no_row_stays_marked_once_the_question_is_answered() {
    for answer in ['n', 'y'] {
        with_loop(|on| {
            typed(on, "dd");
            on.app.state.refresh_listing();
            assert_eq!(warned(on), ["sub/"], "premise");
            assert_eq!(typed(on, &answer.to_string()), [""; 0], "{answer}");
        });
    }
}

#[test]
fn a_delete_typed_ahead_of_a_folder_marks_its_row() {
    with_loop(|on| {
        warned(on);
        let slow = ReadWatch::holding(&on.sub);
        on.keys("\ndd");
        assert_eq!(warned(on), [""; 0], "in the folder being left");
        slow.let_go();
        on.land();
        assert_eq!(warned(on), ["inner.txt"]);
        assert_eq!(typed(on, "n"), [""; 0]);
    });
}

/// Both columns list the folder, and what goes is gone from both.
#[test]
fn a_delete_marks_its_row_in_each_column() {
    for side in [Side::Left, Side::Right] {
        with_loop(|on| {
            let (here, sub) = (on.here.clone(), on.sub.clone());
            on.app.open_second_commander_at(&here);
            let vsplit = on.app.state.active_project_mut().vsplit.as_mut().unwrap();
            vsplit.focus = side;
            on.on(&sub);
            assert_eq!(typed(on, "dd"), ["sub/", "sub/"], "{side:?}");
            assert_eq!(typed(on, "n"), [""; 0], "{side:?}");
        });
    }
}

/// An archive's question lands under the delete's, which stays with its row marked. Once
/// that is answered the archive's comes, and it takes no file.
#[test]
fn no_row_stays_marked_under_another_question() {
    with_loop(|on| {
        typed(on, "dd");
        on.app.state.refresh_listing();
        assert_eq!(warned(on), ["sub/"], "premise");
        on.app.file_archive_outcome(ArchiveOutcome::NeedsConfirm {
            path: on.here.join("big.zip"),
            question: "open it?".into(),
            then: None,
        });
        on.pass();
        assert!(!drawn(&mut on.app).contains("open it?"));
        assert_eq!(warned(on), ["sub/"]);
        on.keys("n");
        on.pass();
        assert!(drawn(&mut on.app).contains("open it?"), "premise");
        assert_eq!(warned(on), [""; 0]);
    });
}

/// The other column shows the inventory, or the graveyard, with an entry that
/// came from the file: that stays, whatever is answered.
#[test]
fn an_entry_that_stays_is_not_marked() {
    use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
    for view in [View::Graveyard, View::Inventory] {
        with_loop(|on| {
            let (here, file) = (on.here.clone(), on.here.join("z.txt"));
            on.app
                .file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
                    sources: vec![YankSource::plain(file.clone())],
                }));
            on.app.apply_inventory_outcomes();
            crate::state::graveyard::Graveyard::write_entry(&file).unwrap();
            on.app.open_second_commander_at(&here);
            if view == View::Inventory {
                on.app.state.toggle_inventory_view();
            } else {
                on.app.state.open_graveyard_view();
            }
            assert_eq!(on.app.state.cur().rows[0].path, file, "premise");
            let vsplit = on.app.state.active_project_mut().vsplit.as_mut().unwrap();
            vsplit.focus = Side::Left;
            on.on(&file);
            let marked = typed(on, "dd");
            assert_eq!(marked.len(), 1, "{marked:?}");
            assert!(marked[0].ends_with("z.txt"), "{marked:?}");
        });
    }
}

/// `R` in the inventory asks about the file its entry came from: the entry is
/// what the user points at.
#[test]
fn an_entry_asked_about_is_marked() {
    use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
    with_loop(|on| {
        on.app
            .file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
                sources: vec![YankSource::plain(on.here.join("z.txt"))],
            }));
        on.app.apply_inventory_outcomes();
        on.app.state.toggle_inventory_view();
        let marked = typed(on, "R");
        assert_eq!(marked.len(), 1, "{marked:?}");
        assert!(marked[0].contains("z.txt"), "{marked:?}");
    });
}

/// In a filtered list, in one sorted the other way and past the last row.
#[test]
fn a_count_marks_the_rows_listed_from_the_cursor_on() {
    with_loop(|on| {
        on.app.state.cur_mut().temp_filter = Some("z.txt".into());
        on.app.state.rebuild_rows();
        assert_eq!(typed(on, "9dd"), ["z.txt"]);
    });
    with_loop(|on| {
        on.app.state.cur_mut().sort_reversed = true;
        on.app.state.apply_sort();
        let col = on.app.state.cur();
        let from = col.rows.iter().skip(col.cursor.index);
        let listed: Vec<String> = from.map(|row| row.display.clone()).collect();
        assert_eq!(typed(on, "9dd"), listed);
    });
}

/// The same name in another folder, and one that differs by case.
#[test]
fn a_row_of_a_like_name_is_not_marked() {
    with_loop(|on| {
        let (here, other) = (on.here.clone(), on.other());
        std::fs::write(other.join("z.txt"), "").unwrap();
        on.app.open_second_commander_at(&other);
        let vsplit = on.app.state.active_project_mut().vsplit.as_mut().unwrap();
        vsplit.focus = Side::Left;
        on.on(&here.join("z.txt"));
        assert_eq!(typed(on, "dd"), ["z.txt"]);
    });
    with_loop(|on| {
        on.app.seed_rows(&["Same.txt", "same.txt"]);
        on.app.state.cur_mut().cursor.index = 1;
        assert_eq!(typed(on, "dd"), ["same.txt"]);
    });
}

/// Any key answers, `^d` too.
#[test]
fn no_row_stays_marked_after_any_answer() {
    let keys = [
        ('y', KeyModifiers::NONE),
        ('q', KeyModifiers::NONE),
        ('d', KeyModifiers::CONTROL),
    ]
    .map(|(c, with)| KeyEvent::new(KeyCode::Char(c), with));
    let named = [KeyCode::Enter, KeyCode::Esc].map(KeyEvent::from);
    for key in keys.into_iter().chain(named) {
        with_loop(|on| {
            assert_eq!(typed(on, "2dd"), ["sub/", "z.txt"], "premise");
            on.send(Event::Key(key));
            assert_eq!(warned(on), [""; 0], "{key:?}");
        });
    }
}

/// Both columns list the folder: a file taken from one is marked in the other.
#[test]
fn what_is_taken_in_one_column_shows_in_both() {
    use crate::app::inventory_ops::{InventoryOp, YankSource, run_inventory_op};
    with_loop(|on| {
        let here = on.here.clone();
        on.app.open_second_commander_at(&here);
        warned(on);
        on.app
            .file_inventory_outcome(run_inventory_op(InventoryOp::Yank {
                sources: vec![YankSource::plain(here.join("z.txt"))],
            }));
        on.app.apply_inventory_outcomes();
        assert_eq!(drawn(&mut on.app).matches("+ z.txt").count(), 2);
    });
}
