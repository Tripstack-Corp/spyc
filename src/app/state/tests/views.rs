//! The directory's list keeps its place while the inventory or the graveyard
//! is shown in its stead (#2896).

use super::*;

/// A column on `f.txt` of `a.txt` to `h.txt`, its list scrolled down to
/// `c.txt`, with two items in the inventory.
fn with_a_place(test: impl FnOnce(&mut AppState)) {
    let tmp = tempfile::tempdir().unwrap();
    crate::state::with_state_root(tmp.path(), || {
        let mut s = test_state();
        for name in ["one", "two"] {
            let path = tmp.path().join(name);
            std::fs::write(&path, name).unwrap();
            s.inventory.yank(&path).unwrap();
        }
        lists(&mut s, &NAMES);
        s.cur_mut().cursor = Cursor {
            index: 5,
            view_top: 2,
        };
        assert_eq!(cursor_name(&s), "f.txt", "premise");
        test(&mut s);
    });
}

const NAMES: [&str; 8] = [
    "a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt", "g.txt", "h.txt",
];

/// The folder is read again, and holds `names`.
fn lists(s: &mut AppState, names: &[&str]) {
    s.apply_refreshed_listing(listing_of(names));
}

fn place(s: &AppState) -> (String, usize, View) {
    (cursor_name(s), s.cur().cursor.view_top, s.cur().view)
}

fn was() -> (String, usize, View) {
    ("f.txt".into(), 2, View::Dir)
}

#[test]
fn the_list_is_where_it_was_once_the_inventory_closes() {
    type Close = fn(&mut AppState);
    let closes: [(&str, Close); 2] = [
        ("i", |s| {
            s.apply(&Action::ToggleInventoryView);
        }),
        ("h", |s| assert!(s.climb().is_empty())),
    ];
    for (key, close) in closes {
        with_a_place(|s| {
            s.apply(&Action::ToggleInventoryView);
            assert_eq!(s.cur().cursor.index, 0, "the inventory starts at its top");
            s.cur_mut().cursor.index = 1;
            close(s);
            assert_eq!(place(s), was(), "{key}");
        });
    }
}

#[test]
fn the_list_is_where_it_was_once_the_graveyard_closes() {
    with_a_place(|s| {
        s.open_graveyard_view();
        s.open_graveyard_view();
        assert_eq!(place(s), was());
        // From one view to the other, and back to the list.
        s.open_graveyard_view();
        s.toggle_inventory_view();
        s.toggle_inventory_view();
        assert_eq!(place(s), was());
    });
}

/// Read again while the inventory is shown, as when `p` puts a file there.
#[test]
fn the_cursor_is_on_its_file_wherever_that_is_by_then() {
    with_a_place(|s| {
        s.toggle_inventory_view();
        let more = ["a.txt", "a1.txt", "b.txt", "f.txt", "g.txt"];
        lists(s, &more);
        s.toggle_inventory_view();
        assert_eq!(cursor_name(s), "f.txt");

        s.toggle_inventory_view();
        lists(s, &["a.txt", "b.txt"]);
        s.toggle_inventory_view();
        assert_eq!(cursor_name(s), "b.txt", "it has gone: its row, clamped");

        s.toggle_inventory_view();
        lists(s, &[]);
        s.toggle_inventory_view();
        assert_eq!(s.cur().cursor.index, 0, "an empty folder");
    });
}

/// Another folder opened from the inventory starts at its top, and has no
/// place of the one before.
#[test]
fn another_folder_has_no_place_of_the_last_one() {
    with_a_place(|s| {
        s.toggle_inventory_view();
        let mut other = listing_of(&NAMES);
        other.dir = PathBuf::from("/tmp/other");
        s.install_listing(Side::Left, other);
        s.toggle_inventory_view();
        assert_eq!(s.cur().cursor.index, 0);
    });
}

/// A session saved with the inventory on screen comes back in the list, on the
/// file the cursor was on there.
#[test]
fn a_save_made_in_the_inventory_has_the_lists_file() {
    with_a_place(|s| {
        s.toggle_inventory_view();
        let (saved, _) = s.draft_column(Side::Left).expect("a file to keep");
        assert_eq!(saved.cursor, Some(PathBuf::from("f.txt")));
    });
}
