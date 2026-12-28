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

/// An archive's question lands over the delete's, which is gone with that:
/// `y` answers the archive's.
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
        assert!(drawn(&mut on.app).contains("open it?"), "premise");
        assert_eq!(warned(on), [""; 0]);
    });
}
