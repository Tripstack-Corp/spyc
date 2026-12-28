//! What is typed after `W l`, before its list is drawn, is for the list.

use super::super::worktree_list::{Trees, branches, is_dated, rows};
use super::*;

/// The time `W l` waits for its list's times is over.
fn wait_is_over(on: &mut Loop) {
    on.app.end_worktrees_wait();
    on.settle();
}

/// `test` with the column in the main worktree of `trees`, whose other ones are
/// `by-its-records` and `by-its-files`, the latter updated last.
fn in_trees(trees: &Trees, test: impl FnOnce(&mut Loop)) {
    with_loop(|on| {
        std::fs::create_dir(trees.repo.join("sub")).unwrap();
        on.app
            .state
            .chdir_side(state::Side::Left, &trees.repo)
            .unwrap();
        on.on(&trees.repo.join("sub"));
        test(on);
    });
}

fn two_trees() -> Trees {
    let trees = Trees::new();
    trees.add("by-its-records", 7_200, 90_000);
    trees.add("by-its-files", 90_000, 3_700);
    trees
}

/// `W l 2 Enter`, typed without a look, goes to the worktree updated last, and
/// what follows it is for that folder.
#[test]
fn a_number_typed_ahead_takes_the_tree_updated_last() {
    let trees = two_trees();
    in_trees(&trees, |on| {
        on.keys("Wl2\n");
        let mut patience = crate::patience::Patience::new("a folder to open");
        while on.dir() == trees.repo {
            patience.tick(|| format!("{:#?}", rows(&on.app)));
            on.pass();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(on.dir(), trees.path("by-its-files"));
    });
}

/// With the true order not known as the list is drawn, a number typed ahead
/// opens nothing: the cursor goes to its row, what follows is dropped, and the
/// next `Enter` opens the row now seen.
#[test]
fn a_number_typed_ahead_of_an_unsure_order_opens_nothing() {
    let trees = two_trees();
    let silent = trees.silence("by-its-files", 3_700);
    in_trees(&trees, |on| {
        on.keys("Wl2\nq");
        let _held = silent.until_reached_as(|| on.pass());
        wait_is_over(on);
        assert_eq!(on.dir(), trees.repo, "it opened something");
        let list = rows(&on.app);
        assert_eq!(branches(&list), ["main", "by-its-records", "by-its-files"]);
        assert!(!is_dated(&list[2]), "premise: {list:#?}");
        let pager = on.app.view.project().pager.as_ref().unwrap();
        assert_eq!(pager.picker_cursor, Some(1));
        assert!(pager.flash.is_some(), "nothing is said");
        on.keys("\n");
        on.land();
        assert_eq!(on.dir(), trees.path("by-its-records"));
    });
}

/// `Esc` gives the list up: it never opens, and the keys are the files' again.
#[test]
fn esc_gives_up_a_list_that_is_still_read() {
    let trees = two_trees();
    let silent = trees.silence("by-its-files", 3_700);
    in_trees(&trees, |on| {
        on.keys("Wl");
        let _held = silent.until_reached_as(|| on.pass());
        on.press(KeyCode::Esc);
        wait_is_over(on);
        assert!(rows(&on.app).is_empty(), "the list opened");
        on.keys("\n");
        on.land();
        assert_eq!(on.dir(), trees.repo.join("sub"));
    });
}

/// A number begun before the list was drawn is as blind when its `Enter`
/// comes after: it opens nothing. One begun since goes to the row it shows.
#[test]
fn a_number_begun_ahead_of_an_unsure_order_opens_nothing_either() {
    for dropped in [false, true] {
        let trees = two_trees();
        let silent = trees.silence("by-its-files", 3_700);
        in_trees(&trees, |on| {
            on.keys("Wl2");
            let _held = silent.until_reached_as(|| on.pass());
            wait_is_over(on);
            assert_eq!(rows(&on.app).len(), 3, "premise");
            if dropped {
                on.press(KeyCode::Esc);
                on.keys("j");
            } else {
                on.keys("\n");
                assert_eq!(on.dir(), trees.repo);
                assert!(!on.app.state.a_folder_is_opening(), "it opens something");
                let pager = on.app.view.project().pager.as_ref().unwrap();
                assert_eq!(pager.picker_cursor, Some(1));
            }
            on.keys("\n");
            on.land();
            assert_eq!(on.dir(), trees.path("by-its-records"));
        });
    }
}
