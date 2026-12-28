//! A table that is used while the rest of its file is still to come.

use super::*;

fn rows(count: usize) -> String {
    let row = |i| format!("{i},name {i}\n");
    "id,name\n".to_owned() + &(1..=count).map(row).collect::<String>()
}

fn cell(app: &App) -> (usize, usize) {
    let view = app.view.project().pager.as_ref().expect("a pager");
    view.table.as_ref().expect("a table").cell()
}

fn said(app: &App) -> String {
    let view = app.view.project().pager.as_ref().expect("a pager");
    view.flash.clone().unwrap_or_default()
}

fn press(app: &mut App, keys: &str) {
    for c in keys.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            c => KeyCode::Char(c),
        };
        app.handle_pager_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
}

/// The first rows can be read, and `G`, `:N` and a search go on by themselves.
#[test]
fn a_table_is_used_before_its_end_is_there() {
    const ROWS: usize = 20_000;
    for (keys, waits, at) in [
        ("jjl", "", (2, 1)),
        ("G", "the end so far", (ROWS - 1, 0)),
        (":19000\n", ":19000 waits", (18_999, 0)),
        ("/name 18000\n", "no matches so far", (17_999, 1)),
        ("Gk", "", (0, 0)),
    ] {
        with_feed(
            "a.csv",
            rows(ROWS).as_bytes(),
            16 * 1024,
            BIG,
            |app, feed| {
                assert!(feed.next(app));
                press(app, keys);
                assert!(said(app).contains(waits), "{keys:?}: {}", said(app));
                let before = cell(app);
                assert!(before.0 < ROWS / 2, "{keys:?} in the first rows");
                while feed.next(app) {}
                let wanted = if keys == "Gk" { before } else { at };
                assert_eq!(cell(app), wanted, "{keys:?}");
            },
        );
    }
}

/// A column's name is gone to only once no row can have the text.
#[test]
fn a_column_is_found_by_its_name_once_every_row_has_come() {
    for (query, at) in [("/NAME 19999\n", (19_998, 1)), ("/id\n", (0, 0))] {
        with_feed(
            "a.csv",
            rows(20_000).as_bytes(),
            16 * 1024,
            BIG,
            |app, feed| {
                assert!(feed.next(app));
                press(app, "l");
                press(app, query);
                assert_eq!(cell(app), (0, 1), "{query:?} waits");
                while feed.next(app) {}
                assert_eq!(cell(app), at, "{query:?}");
            },
        );
    }
}

/// A search that finds nothing by the end says so.
#[test]
fn a_search_that_finds_nothing_says_so_at_the_end() {
    with_feed(
        "a.csv",
        rows(20_000).as_bytes(),
        16 * 1024,
        BIG,
        |app, feed| {
            assert!(feed.next(app));
            press(app, "/nowhere\n");
            while feed.next(app) {}
            assert_eq!(said(app), "no matches");
        },
    );
}

/// Each part costs the loop the same: the rows there are aren't gone over
/// again. The pieces hold every row once.
#[test]
fn every_row_comes_once_in_parts_of_any_size() {
    let text = rows(30_000);
    for part in [1000, 70_000, 1 << 20] {
        with_feed("a.csv", text.as_bytes(), part, BIG, |app, feed| {
            while feed.next(app) {}
            let view = app.view.project().pager.as_ref().unwrap();
            assert_eq!(view.line_count(), 30_000, "in parts of {part}");
        });
    }
}

/// A long search begun before all the rows are there looks into those that come
/// meanwhile too, whichever part of the file it is in then.
#[test]
fn a_long_search_goes_on_in_the_rows_that_come() {
    const ROWS: usize = 100_000;
    let rows = "7,\"last, first\"\n".repeat(ROWS);
    let text = format!("id,name\n{rows}8,\"a \"\"b\"\"\"\n");
    for (before, query, at) in [
        (1, "/\"\n", Some((ROWS, 1))),
        (12, "/\"\n", Some((ROWS, 1))),
        (12, "/name\n", Some((0, 1))),
        (12, "/t, first\"\n", None),
    ] {
        with_feed("a.csv", text.as_bytes(), 100_000, BIG, |app, feed| {
            for _ in 0..before {
                assert!(feed.next(app));
            }
            press(app, query);
            app.settle_table_searches();
            while feed.next(app) {}
            let view = |app: &App| {
                app.view
                    .project()
                    .pager
                    .as_ref()
                    .unwrap()
                    .is_searching_a_table()
            };
            assert!(view(app) || query == "/name\n", "{query:?} after {before}");
            app.settle_table_searches();
            while view(app) {
                app.runtime.table_finds.wait_for_one();
                app.settle_table_searches();
            }
            assert_eq!(
                cell(app),
                at.unwrap_or_default(),
                "{query:?} after {before}"
            );
            assert_eq!(said(app), if at.is_some() { "" } else { "no matches" });
        });
    }
}
