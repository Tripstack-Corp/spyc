//! A click on a file row moves the cursor there and copies nothing; only a drag
//! that ends on another row copies. The same in either column, inside an
//! archive and in the graveyard's list. Every event goes through
//! `App::handle_input`, as the terminal's do.

use super::clicks::{drawn_at, listing};
use super::*;
use crossterm::event::{Event, MouseButton, MouseEvent, MouseEventKind};

const DOWN: MouseEventKind = MouseEventKind::Down(MouseButton::Left);
const DRAG: MouseEventKind = MouseEventKind::Drag(MouseButton::Left);
const UP: MouseEventKind = MouseEventKind::Up(MouseButton::Left);

/// What a gesture put on the clipboard: `steps` are its events, in order. It
/// is never the second half of a double-click.
fn copied(
    app: &mut App,
    modifiers: KeyModifiers,
    steps: &[(MouseEventKind, (u16, u16))],
) -> Vec<String> {
    app.view.last_list_click = None;
    let mut copied = Vec::new();
    for &(kind, (column, row)) in steps {
        let event = Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers,
        });
        let effects = app.handle_input(event).expect("a mouse event is handled");
        copied.extend(effects.into_iter().filter_map(|effect| match effect {
            Effect::CopyToClipboard { text, .. } => Some(text),
            _ => None,
        }));
    }
    copied
}

/// The name under the cursor of the column in use.
fn under_cursor(app: &App) -> &str {
    let col = app.state.cur();
    &col.rows[col.cursor.index].display
}

/// Every way to let go on the row `name` that was pressed: at once, after the
/// pointer went along the row, and after it went to the row `other` and back.
/// None copies, the cursor is on the row, and no row stays selected.
fn clicks_copy_nothing(app: &mut App, name: &str, other: &str) {
    let at = drawn_at(app, name);
    let along = (at.0 + 3, at.1);
    let off = drawn_at(app, other);
    let gestures = [
        vec![(DOWN, at), (UP, at)],
        vec![(DOWN, at), (UP, along)],
        vec![(DOWN, at), (DRAG, along), (DRAG, at), (UP, along)],
        vec![(DOWN, at), (DRAG, off), (DRAG, along), (UP, along)],
    ];
    for modifiers in [KeyModifiers::NONE, KeyModifiers::CONTROL] {
        for steps in &gestures {
            let copied = copied(app, modifiers, steps);
            assert_eq!(copied, [""; 0], "{name}: {modifiers:?} {steps:?}");
            assert_eq!(under_cursor(app), name, "{modifiers:?} {steps:?}");
            assert_eq!(app.view.list_selection, None, "{modifiers:?} {steps:?}");
        }
    }
}

/// A drag from the row `from` to the row `to` copies `names`, one a line.
fn drag_copies(app: &mut App, from: &str, to: &str, names: &str) {
    let (from, to) = (drawn_at(app, from), drawn_at(app, to));
    let steps = [(DOWN, from), (DRAG, to), (UP, to)];
    assert_eq!(copied(app, KeyModifiers::NONE, &steps), [names]);
    assert!(app.view.list_selection.is_some(), "the rows stay selected");
}

#[test]
fn a_click_on_a_file_row_copies_nothing_and_a_drag_does() {
    listing(|app, _| {
        clicks_copy_nothing(app, "notes.txt", "docs/");
        clicks_copy_nothing(app, "docs/", "notes.txt");
        drag_copies(app, "docs/", "notes.txt", "docs/\nnotes.txt");
        drag_copies(app, "notes.txt", "docs/", "docs/\nnotes.txt");
    });
}

#[test]
fn a_click_in_column_b_copies_nothing_and_a_drag_does() {
    listing(|app, work| {
        let there = work.with_file_name("there");
        std::fs::create_dir(&there).unwrap();
        for name in ["one.txt", "two.txt"] {
            std::fs::write(there.join(name), "").unwrap();
        }
        app.open_second_commander_at(&there);
        clicks_copy_nothing(app, "two.txt", "one.txt");
        drag_copies(app, "one.txt", "two.txt", "one.txt\ntwo.txt");
    });
}

/// A click after a drag takes the drag's rows out of the highlight.
#[test]
fn a_click_clears_an_older_selection() {
    listing(|app, _| {
        drag_copies(app, "docs/", "notes.txt", "docs/\nnotes.txt");
        let at = drawn_at(app, "docs/");
        assert_eq!(
            copied(app, KeyModifiers::NONE, &[(DOWN, at), (UP, at)]),
            [""; 0]
        );
        assert_eq!(app.view.list_selection, None);
    });
}

/// The graveyard's list and the inventory's are lists of rows too.
#[test]
fn a_click_in_the_graveyard_and_the_inventory_copies_nothing() {
    for view in [crate::app::View::Graveyard, crate::app::View::Inventory] {
        listing(|app, work| {
            let col = app.state.cur_mut();
            col.view = view;
            col.rows = ["gone.txt", "older.txt"]
                .map(|name| crate::app::RowData {
                    path: work.join(name),
                    display: name.into(),
                    kind: crate::fs::EntryKind::File,
                    deleted: false,
                    away: false,
                    entry_id: None,
                })
                .into();
            app.state.cur_mut().list_generation += 1;
            clicks_copy_nothing(app, "older.txt", "gone.txt");
            drag_copies(app, "gone.txt", "older.txt", "gone.txt\nolder.txt");
        });
    }
}

/// The words an empty list shows are no row: a click or a drag on them selects
/// and copies nothing, and a double-click opens nothing.
#[test]
fn a_click_on_the_words_of_an_empty_list_does_nothing() {
    listing(|app, _| {
        app.state.toggle_inventory_view();
        let at = drawn_at(app, "The inventory is empty");
        let below = (at.0, at.1 + 1);
        for steps in [
            &[(DOWN, at), (UP, at)][..],
            &[(DOWN, at), (DRAG, below), (UP, below)],
        ] {
            assert_eq!(copied(app, KeyModifiers::NONE, steps), [""; 0]);
            assert_eq!(app.view.list_selection, None);
        }
        assert!(super::clicks::double_click(app, at).is_empty());
        assert_eq!(app.state.cur().view, crate::app::View::Inventory);
        assert_eq!(app.state.cur().cursor.index, 0);
    });
}

/// The list may page or grow under a button that is held: a pointer that
/// didn't move has dragged over nothing.
#[test]
fn a_press_that_never_moved_copies_nothing_though_the_rows_did() {
    listing(|app, work| {
        for n in 0..600 {
            std::fs::write(work.join(format!("row{n:03}")), "").unwrap();
        }
        app.state.refresh_listing();
        let at = drawn_at(app, "row000");
        assert_eq!(copied(app, KeyModifiers::NONE, &[(DOWN, at)]), [""; 0]);
        let last = app.state.cur().rows.len() - 1;
        app.state.cur_mut().cursor.index = last;
        super::clicks::drawn(app);
        assert_ne!(app.state.cur().cursor.view_top, 0, "premise: another page");
        assert_eq!(copied(app, KeyModifiers::NONE, &[(UP, at)]), [""; 0]);
        assert_eq!(app.view.list_selection, None);
    });
}
