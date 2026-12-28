//! A CSV file under the user's keys.

use std::path::{Path, PathBuf};

use super::*;
use crate::app::pager_handler::with_limits;

/// An app with `text` open from a file called `name`, as `Enter` opens it.
fn opened<T>(name: &str, text: &str, test: impl FnOnce(&mut App, &Path) -> T) -> T {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(name);
    std::fs::write(&path, text).unwrap();
    crate::state::with_state_root(&tmp.path().join("state"), || {
        let mut app = App::test_app(tmp.path().to_path_buf());
        open(&mut app, &path);
        test(&mut app, &path)
    })
}

fn open(app: &mut App, path: &Path) {
    let view = app.build_pager_view_for_file(path, None).expect("it opens");
    app.set_pager(view);
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager")
}

fn cell(app: &App) -> (usize, usize) {
    pager(app).table.as_ref().expect("a table").cell()
}

fn press(app: &mut App, keys: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    for c in keys.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\u{1b}' => KeyCode::Esc,
            c => KeyCode::Char(c),
        };
        effects = app.handle_pager_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    effects
}

const TEXT: &str = "id,name,note\n1,Ann,\"a \"\"b\"\"\"\n2,Bob,\n3,Cy,\"x\ny\"\n4,Dee,z\n";

#[test]
fn the_keys_move_by_row_and_by_column() {
    opened("a.csv", TEXT, |app, _| {
        for (keys, at) in [
            ("jj", (2, 0)),
            ("l", (2, 1)),
            ("$", (2, 2)),
            ("k", (1, 2)),
            ("0", (1, 0)),
            ("G", (3, 0)),
            ("g", (0, 0)),
            (":3\n", (2, 0)),
            ("h", (2, 0)),
            ("/dee\n", (3, 1)),
        ] {
            press(app, keys);
            assert_eq!(cell(app), at, "{keys:?}");
        }
        // On its side, the fields go down and the records across.
        press(app, "g\njjl");
        assert_eq!(cell(app), (1, 2));
        press(app, "\u{1b}j");
        assert_eq!(cell(app), (2, 2), "Esc turns it back");
        press(app, "q");
        assert!(app.view.project().pager.is_none());
    });
}

#[test]
fn y_copies_the_field_and_capital_y_the_row_as_written() {
    opened("a.csv", TEXT, |app, _| {
        press(app, "$");
        for (key, wanted) in [("y", "a \"b\""), ("Y", "1,Ann,\"a \"\"b\"\"\"")] {
            let effects = press(app, key);
            let [Effect::CopyToPagerClipboard { text, .. }] = effects.as_slice() else {
                panic!("{key} copies: {effects:?}");
            };
            assert_eq!(text, wanted);
        }
    });
}

/// `m` shows the file as written, on the same record, and back.
#[test]
fn m_turns_to_the_file_as_written_and_back() {
    let rows: Vec<String> = (1..200).map(|i| format!("{i},\"a\nb\"\n")).collect();
    let rows = rows.concat();
    opened("a.csv", &format!("id,note\n{rows}"), |app, _| {
        press(app, ":100\nm");
        assert!(pager(app).table.is_none());
        let line = pager(app).scroll;
        assert_eq!(pager(app).lines[line].to_string(), "100,\"a");
        press(app, "jm");
        assert_eq!(cell(app).0, 99, "its second line is the same record");
        assert!(press(app, "V").is_empty() && !pager(app).is_placement());
    });
}

/// A table is found again where it was left, and the text at the same place.
#[test]
fn a_table_opens_where_it_was_left() {
    let rows: Vec<String> = (1..200).map(|i| format!("{i},\"a\nb\"\n")).collect();
    let rows = rows.concat();
    opened("a.csv", &format!("id,note\n{rows}"), |app, path| {
        press(app, ":100\nq");
        open(app, path);
        assert_eq!(cell(app).0, 99);
    });
}

#[test]
fn a_file_that_is_no_table_opens_as_text_and_says_so() {
    for text in ["just\nsome\nlines\n", ""] {
        opened("a.csv", text, |app, _| {
            assert!(pager(app).table.is_none());
            assert_eq!(pager(app).line_count(), text.lines().count());
            let said = pager(app).flash.as_deref();
            assert_eq!(said, Some("not a table: shown as text"));
        });
    }
    opened("a.csv", "a,b\0\n1,2\n", |app, _| {
        assert!(pager(app).title.contains("[hex]"));
    });
}

#[test]
fn a_tsv_and_a_file_that_is_not_utf8_are_tables_too() {
    opened("a.tsv", "a\tb\n1,5\t2\n", |app, _| {
        press(app, "l");
        assert_eq!(pager(app).table.as_ref().unwrap().field(), "2");
    });
    opened("a.csv", "", |app, path| {
        std::fs::write(path, b"a,b\ncaf\xe9,2\n").unwrap();
        open(app, path);
        assert_eq!(pager(app).table.as_ref().unwrap().field(), "caf\u{fffd}");
        assert!(pager(app).title.contains("not UTF-8"));
    });
}

/// A table longer than the limit says where it ends, and `D` opens one in the
/// pager up to there.
#[test]
fn a_table_past_the_limit_says_that_it_is_cut() {
    let text = "a,b\n".to_owned() + &"1,2\n".repeat(50);
    with_limits(43, 5, || {
        opened("a.csv", &text, |app, _| {
            assert!(pager(app).title.contains("truncated"));
            assert_eq!(pager(app).line_count(), 10);
        });
    });
}

/// A file too long for text has room as a table only if it is one.
#[test]
fn a_long_file_goes_to_the_pager_only_as_a_table() {
    use crate::app::pager_handler::loading::has_room_for;
    let tmp = tempfile::tempdir().unwrap();
    let limits = super::super::loading::Limits::current();
    let long = limits.bytes + 1;
    for (name, text, room) in [
        ("a.csv", "a,b\n1,2\n", true),
        ("one.csv", "a\nb\n", false),
        ("a.txt", "a,b\n1,2\n", false),
    ] {
        let path = tmp.path().join(name);
        std::fs::write(&path, text).unwrap();
        assert_eq!(has_room_for(&path, long), room, "{name}");
        assert!(has_room_for(&path, limits.bytes));
        assert!(!has_room_for(&path, limits.table + 1));
    }
}

/// The preview beside the list reads its file again and stays on the record.
#[test]
fn a_preview_read_again_stays_on_its_record() {
    use crate::app::preview_ops::{PreviewReloadReq, reload};
    opened("a.csv", TEXT, |app, path| {
        assert!(app.load_right_preview(path));
        let on_preview = |app: &mut App| {
            let view = app.view.project_mut().right_pager.as_mut();
            let table = view.expect("a preview").table.as_mut();
            table.expect("a table").move_rows(1);
        };
        on_preview(app);
        std::fs::write(path, TEXT.replacen("1,Ann", "0,New,\n1,Ann", 1)).unwrap();
        let again = reload(PreviewReloadReq {
            path: PathBuf::from(path),
            theme: app.view.theme.clone(),
            other_side: true,
            wrap_width: 80,
            outline: app.outline_look(),
        });
        app.runtime.preview_results.land(again);
        assert!(app.apply_preview_reloads());
        let view = app.view.project().right_pager.as_ref().unwrap();
        assert_eq!(view.table.as_ref().unwrap().row_as_written(), "2,Bob,");
    });
}

/// Text that `m` asked for in the preview is still text once its file has been
/// saved again.
#[test]
fn a_preview_turned_to_text_stays_text_when_its_file_changes() {
    opened("a.csv", TEXT, |app, path| {
        press(app, "q");
        assert!(app.load_right_preview(path));
        let preview = app.view.project_mut().right_pager.take();
        app.set_pager(preview.expect("a preview"));
        press(app, "m");
        app.view.project_mut().right_pager = app.view.project_mut().pager.take();
        std::fs::write(path, format!("{TEXT}5,Eve,\n")).unwrap();
        app.kick_preview_reload();
        app.runtime.preview_results.wait_for_one();
        assert!(app.apply_preview_reloads());
        let view = app.view.project().right_pager.as_ref().unwrap();
        assert!(view.table.is_none());
        assert_eq!(view.line_count(), 7);
    });
}

/// The keys for what only the text has say so, and where that is.
#[test]
fn a_key_for_the_text_alone_says_where_the_text_is() {
    opened("a.csv", TEXT, |app, _| {
        for (key, why) in [
            ("V", "no lines to select"),
            ("w", "whitespace"),
            ("W", "wrap"),
        ] {
            press(app, key);
            let said = pager(app).flash.clone().unwrap_or_default();
            assert!(
                said.contains(why) && said.contains("m shows"),
                "{key}: {said}"
            );
        }
    });
}

/// A table so long that a search for a quote in it, which every row may have,
/// is no work for the loop. Only the last row has one.
fn with_a_long_table(test: impl FnOnce(&mut App)) {
    let rows = "7,\"last, first\"\n".repeat(LONG);
    let text = format!("id,name\n{rows}8,\"a \"\"b\"\"\"\n");
    opened("a.csv", &text, |app, _| {
        let mut patience = crate::patience::Patience::new("the table to be in");
        while !app.runtime.project().file_loads.is_empty() {
            patience.tick(|| "the table is never all in".to_owned());
            std::thread::sleep(std::time::Duration::from_millis(1));
            app.drain_file_loads();
        }
        assert_eq!(pager(app).line_count(), LONG + 1);
        test(app);
    });
}

const LONG: usize = 100_000;

fn said(app: &App) -> &str {
    pager(app).flash.as_deref().unwrap_or_default()
}

/// Let the searches of the tables come to their end.
fn finish_searches(app: &mut App) {
    loop {
        app.settle_table_searches();
        if !pager(app).is_searching_a_table() {
            break;
        }
        app.runtime.table_finds.wait_for_one();
    }
}

/// The key that starts a long search is done at once, and the field it finds
/// is gone to when it lands, forward and back.
#[test]
fn a_long_search_leaves_the_loop_free() {
    with_a_long_table(|app| {
        for (to, keys, from) in [("g0", "/\"\n", 0), ("g0", "n", 0), ("G0", "?\"\n", LONG)] {
            press(app, to);
            press(app, keys);
            assert_eq!(
                (said(app), cell(app)),
                ("searching…", (from, 0)),
                "{keys:?}"
            );
            finish_searches(app);
            assert_eq!((said(app), cell(app)), ("", (LONG, 1)), "{keys:?}");
        }
        // Every row has it as written, and none in a field.
        press(app, "/t, first\"\n");
        assert_eq!(said(app), "searching…");
        finish_searches(app);
        assert_eq!((said(app), cell(app)), ("no matches", (LONG, 1)));
    });
}

/// The next key ends a long search, and what it finds is gone to no more. `Esc`
/// does no more than that: the table stays open.
#[test]
fn the_next_key_ends_a_long_search() {
    with_a_long_table(|app| {
        for (key, at) in [("j", (1, 0)), ("\u{1b}", (0, 0)), ("w", (0, 0))] {
            press(app, "g0/\"\n");
            assert!(pager(app).is_searching_a_table(), "{key:?}");
            app.settle_table_searches();
            press(app, key);
            assert!(!pager(app).is_searching_a_table(), "{key:?}");
            assert_ne!(said(app), "searching…");
            app.runtime.table_finds.wait_for_one();
            app.settle_table_searches();
            assert_eq!(cell(app), at, "{key:?}");
        }
    });
}

/// Closing the table ends its search too.
#[test]
fn a_table_that_closes_ends_its_search() {
    with_a_long_table(|app| {
        press(app, "/\"\n");
        assert!(pager(app).is_searching_a_table());
        app.settle_table_searches();
        app.view.project_mut().pager = None;
        app.runtime.table_finds.wait_for_one();
        assert!(!app.settle_table_searches());
    });
}

/// Every worker started so far has landed its answer, `count` of them.
fn answers_are_in(app: &mut App, count: usize) {
    while app.runtime.table_finds.len() < count {
        app.runtime.table_finds.wait_for_one();
    }
}

/// The answer to a search that another took the place of moves no one, whether
/// it lands before the other's or with it.
#[test]
fn an_old_searchs_answer_never_moves_the_new_one() {
    with_a_long_table(|app| {
        for together in [false, true] {
            press(app, "g0/\"\n");
            app.settle_table_searches();
            if !together {
                answers_are_in(app, 1);
            }
            press(app, "/t, first\"\n");
            assert_eq!(said(app), "searching…");
            if together {
                app.settle_table_searches();
                answers_are_in(app, 2);
            }
            finish_searches(app);
            assert_eq!((said(app), cell(app)), ("no matches", (0, 0)), "{together}");
        }
    });
}

/// `n` held down while it looks begins again at each key, and one answer is
/// gone to in the end.
#[test]
fn n_held_down_goes_to_one_hit() {
    with_a_long_table(|app| {
        press(app, "/\"\n");
        for _ in 0..20 {
            app.settle_table_searches();
            press(app, "n");
            assert_eq!((said(app), cell(app)), ("searching…", (0, 0)));
        }
        finish_searches(app);
        assert_eq!((said(app), cell(app)), ("", (LONG, 1)));
    });
}

/// `m`, `q` and the chord to the view before end a search, and its answer then
/// moves nothing.
#[test]
fn a_key_that_leaves_the_table_ends_its_search() {
    for keys in ["m", "q", "[b", "\n", "/"] {
        with_a_long_table(|app| {
            press(app, "/\"\n");
            app.settle_table_searches();
            press(app, keys);
            answers_are_in(app, 1);
            assert!(
                !app.settle_table_searches(),
                "{keys:?} leaves it unanswered"
            );
            let view = app.view.project().pager.as_ref();
            assert_eq!(view.is_none(), keys == "q");
            assert!(view.is_none_or(|view| view.flash.as_deref() != Some("searching…")));
            assert!(view.is_none_or(|view| view.reading_line() == 0), "{keys:?}");
        });
    }
}

/// The wheel moves the reader while it looks: the answer is dropped, and it is
/// said no more that it looks. Where the reader's cell stays, it is gone to.
#[test]
fn the_wheel_takes_the_reader_from_a_search() {
    with_a_long_table(|app| {
        for (by, at) in [(50, (50, 0)), (0, (LONG, 1))] {
            press(app, "g0/\"\n");
            app.settle_table_searches();
            let view = app.view.project_mut().pager.as_mut().unwrap();
            view.table.as_mut().unwrap().scroll(by, 20);
            finish_searches(app);
            assert_eq!((said(app), cell(app)), ("", at));
        }
    });
}

/// A preview's file changes while a search in it goes on: the new rows aren't
/// the ones it looked in, so its answer is dropped. Where a folder took the
/// file's place the old rows stay and it is gone to.
#[test]
fn a_preview_read_again_drops_its_search() {
    let grown = |text: &str| Some(format!("{text}9,\"more \"\"\"\n"));
    let shrunk = |_: &str| Some("id,name\n1,a\n2,b\n".to_owned());
    let folder = |_: &str| None;
    let cases: [(&str, &dyn Fn(&str) -> Option<String>); 3] =
        [("grown", &grown), ("shrunk", &shrunk), ("folder", &folder)];
    for (what, change) in cases {
        with_a_long_table(|app| {
            let path = pager(app).source_path.clone().unwrap();
            press(app, "jjj/\"\n");
            app.view.project_mut().right_pager = app.view.project_mut().pager.take();
            app.settle_table_searches();
            answers_are_in(app, 1);
            if let Some(text) = change(&std::fs::read_to_string(&path).unwrap()) {
                std::fs::write(&path, text).unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
            app.kick_preview_reload();
            app.runtime.preview_results.wait_for_one();
            assert!(app.apply_preview_reloads());
            app.settle_table_searches();
            let view = app.view.project().right_pager.as_ref().unwrap();
            let at = view.table.as_ref().unwrap().cell();
            let wanted = [("grown", (3, 0)), ("shrunk", (1, 0)), ("folder", (LONG, 1))];
            assert!(wanted.contains(&(what, at)), "{what}: {at:?}");
            assert!(!view.is_searching_a_table(), "{what}");
            assert_ne!(view.flash.as_deref(), Some("searching…"), "{what}");
        });
    }
}
