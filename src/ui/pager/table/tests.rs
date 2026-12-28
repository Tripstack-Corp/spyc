//! A table on the screen and under the reader's keys.

use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::rows::Splitter;
use super::*;
use crate::ui::theme::Theme;

/// How much was read and formatted, for the tests that hold a frame to what it
/// shows.
pub(super) mod work {
    use std::cell::Cell;

    thread_local! {
        static DONE: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        static READERS: Cell<usize> = const { Cell::new(0) };
    }

    pub fn reader() {
        READERS.set(READERS.get() + 1);
    }

    /// The readers `f` makes, each of which costs as much as many records.
    pub fn readers_during(f: impl FnOnce()) -> usize {
        READERS.set(0);
        f();
        READERS.get()
    }

    pub fn record() {
        DONE.set((DONE.get().0 + 1, DONE.get().1));
    }

    pub fn cell() {
        DONE.set((DONE.get().0, DONE.get().1 + 1));
    }

    /// The records read and the cells formatted by `f`.
    pub fn during(f: impl FnOnce()) -> (usize, usize) {
        DONE.set((0, 0));
        f();
        DONE.get()
    }
}

/// `text`, separated by commas, as a table in a pager over the full width.
fn view(text: &str) -> PagerView {
    let mut view = PagerView::new_styled("a.csv", Vec::new());
    view.full_width = true;
    let mut splitter = Splitter::new(b',');
    for rows in [splitter.feed(text), splitter.finish()]
        .into_iter()
        .flatten()
    {
        view.append_rows(b',', rows);
    }
    view
}

/// [`view`] of a file read `part` bytes at a time.
fn view_in_parts(text: &str, part: usize) -> PagerView {
    let mut view = PagerView::new_styled("a.csv", Vec::new());
    let mut splitter = Splitter::new(b',');
    let (mut parts, mut rest) = (Vec::new(), text);
    while !rest.is_empty() {
        let (next, after) = rest.split_at(rest.ceil_char_boundary(part.min(rest.len())));
        parts.extend(splitter.feed(next));
        rest = after;
    }
    parts.extend(splitter.finish());
    for rows in parts {
        view.append_rows(b',', rows);
    }
    view
}

fn table(view: &mut PagerView) -> &mut Table {
    view.table.as_mut().expect("a table")
}

fn draw(view: &PagerView, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let theme = Theme::default();
    let frame = terminal
        .draw(|frame| crate::ui::pager::render(frame, frame.area(), view, &theme))
        .unwrap();
    let buffer = frame.buffer;
    let row = |y| {
        let mut out = String::new();
        let mut skip = 0;
        for x in 0..width {
            let symbol = buffer[(x, y)].symbol();
            if skip == 0 {
                out.push_str(symbol);
            }
            skip = crate::ui::display_width(symbol).max(skip).saturating_sub(1);
        }
        out.trim_end().to_owned()
    };
    (0..height).map(row).collect()
}

/// `count` rows of an `id` and a `name`.
fn many(count: usize) -> String {
    let rows = (1..=count).map(|i| format!("{i},name {i}\n"));
    "id,name\n".to_owned() + &rows.collect::<String>()
}

#[test]
fn columns_line_up_under_their_header_with_numbers_at_the_right() {
    let view = view("id,name,price\n1,漢字,9.50\n22,\"a\nb\",1200\n333,x\ty,3\n");
    assert_eq!(
        draw(&view, 40, 6),
        [
            "   id  name  price",
            "1   1  漢字   9.50",
            "2  22  a^Jb   1200",
            "3 333  x^Iy      3",
            "[EOF]",
            "~",
        ]
    );
}

#[test]
fn the_header_stays_as_the_rows_go_by() {
    let mut view = view(&many(500));
    table(&mut view).go_to_last_row();
    let screen = draw(&view, 40, 5);
    assert_eq!(screen[0], "     id  name");
    assert_eq!(screen[1], "498 498  name 498");
    assert_eq!(screen[3], "500 500  name 500");
    assert_eq!(screen[4], "[EOF]");
    table(&mut view).move_rows(-1);
    assert_eq!(draw(&view, 40, 5), screen, "the cursor moves on the screen");
}

/// A frame of a long and wide file costs what it shows. Counted, not timed.
#[test]
fn a_frame_formats_only_what_is_on_the_screen() {
    let wide = |i: usize| (0..5000).map(|c| format!("{i}.{c}")).collect::<Vec<_>>();
    let wide: String = (0..60).map(|i| wide(i).join(",") + "\n").collect();
    for (text, columns) in [(many(200_000), 2), (wide, 5000)] {
        let mut view = view(&text);
        for go in [
            (|_| {}) as fn(&mut Table),
            |t| t.page(20),
            Table::go_to_last_column,
            Table::go_to_last_row,
            |t| t.move_columns(-1),
            Table::turn,
            |t| t.next_line_of_the_record(false, 20),
        ] {
            let (records, cells) = work::during(|| {
                go(table(&mut view));
                draw(&view, 80, 21);
            });
            assert!(records <= 20, "{records} records of {columns} columns");
            assert!(cells <= 21 * 40, "{cells} cells of {columns} columns");
        }
    }
}

/// The reader's column comes into view and no further, and one too wide for
/// the room is cut.
#[test]
fn the_readers_column_is_on_the_screen_at_any_width() {
    let long = "x".repeat(100);
    let mut view = view(&format!("aaaa,bbbb,cccc,dddd,{long}\n1,2,3,4,{long}\n"));
    for width in [40, 20, 12, 6, 3, 1] {
        for col in [0, 4, 3, 1] {
            table(&mut view).go_to(0, col);
            let head = draw(&view, width, 3).remove(0);
            if width >= 12 {
                let name = ["aaaa", "bbbb", "cccc", "dddd", "xxxx"][col];
                assert!(head.contains(name), "column {col} in {width}: {head}");
            }
        }
    }
    table(&mut view).go_to(0, 4);
    assert!(draw(&view, 20, 3)[1].ends_with('…'));
}

#[test]
fn a_bordered_table_says_where_the_reader_is_and_how_many_rows_there_are() {
    let mut view = view(&many(1200));
    view.full_width = false;
    table(&mut view).go_to(11, 1);
    let screen = draw(&view, 80, 20).join("\n");
    assert!(screen.contains("(1200 rows)"), "{screen}");
    assert!(screen.contains("row 12/1200 · col 2/2"), "{screen}");
    let narrow = draw(&view, 24, 20).join("\n");
    assert!(narrow.contains("12/1200"), "{narrow}");
}

/// A record on its side: a field per line, all of a long one, and its line
/// ends as line ends.
#[test]
fn a_record_on_its_side_has_a_field_per_line() {
    let mut view = view("id,name,note\n1,Ann,\"one\ntwo three four\"\n2,Bob,\n");
    table(&mut view).turn();
    assert_eq!(
        draw(&view, 16, 7),
        [
            "id    1",
            "name  Ann",
            "note  one",
            "      two three",
            "      four",
            "~",
            "~"
        ]
    );
    table(&mut view).move_rows(1);
    assert_eq!(draw(&view, 16, 3), ["id    2", "name  Bob", "note"]);
    table(&mut view).turn();
    assert_eq!(table(&mut view).cell(), (1, 0));
}

/// A field taller than the screen is read to its end a line at a time, and
/// back.
#[test]
fn a_tall_field_is_read_to_its_end() {
    let mut view = view("id,note,last\n1,\"1\n2\n3\n4\n5\",z\n");
    table(&mut view).turn();
    let mut seen = Vec::new();
    for _ in 0..6 {
        let screen = draw(&view, 20, 3);
        seen.push(screen.concat().replace([' ', '~'], ""));
        table(&mut view).next_line_of_the_record(true, 3);
    }
    assert_eq!(table(&mut view).cell(), (0, 2));
    assert_eq!(
        seen,
        ["id1note12", "note123", "234", "345", "lastz", "lastz"]
    );
}

fn search(view: &mut PagerView, query: &str, backward: bool) -> bool {
    if backward {
        view.begin_search_backward();
    } else {
        view.begin_search();
    }
    query.chars().for_each(|c| view.search_push_char(c));
    view.commit_search(10)
}

/// `/` goes to each field that has the text, in the order they are read, round
/// the end, and `?` the other way.
#[test]
fn a_search_goes_from_field_to_field() {
    let mut view = view("a,b,c\nx,Hit,hit\n1,2,3\nhit,\"say \"\"hit\"\"\",\n");
    let cells = [(0, 1), (0, 2), (2, 0), (2, 1), (0, 1)];
    assert!(search(&mut view, "hit", false));
    for (i, cell) in cells.into_iter().enumerate() {
        assert_eq!(table(&mut view).cell(), cell, "hit {i}");
        view.repeat_table_search(false);
    }
    assert!(search(&mut view, "hit", true));
    for cell in [(0, 2), (0, 1), (2, 1), (2, 0), (0, 2)] {
        assert_eq!(table(&mut view).cell(), cell);
        view.repeat_table_search(false);
    }
    view.repeat_table_search(true);
    assert_eq!(table(&mut view).cell(), (0, 2), "N goes the other way");
    assert!(search(&mut view, "y \"h", false), "a quote in a field");
    assert_eq!(table(&mut view).cell(), (2, 1));
    // `t` and `h` are in two fields with a comma between them.
    assert!(!search(&mut view, "t,h", false));
    assert!(!search(&mut view, "none", false));
    assert!(draw(&view, 40, 9)[8].starts_with("/none"));
    assert!(search(&mut view, "", false));
    assert!(
        draw(&view, 40, 9)[8].starts_with('~'),
        "an empty one ends it"
    );
}

/// A search for what parts the fields doesn't take every row apart.
#[test]
fn a_search_reads_only_the_rows_that_can_have_it() {
    let mut view = view(&(many(20_000) + "7,\"last, first\"\n"));
    let (records, _) = work::during(|| assert!(search(&mut view, ",", false)));
    assert_eq!(table(&mut view).cell(), (20_000, 1));
    assert!(records < 10, "{records} records");
}

/// What a search finds comes into view, down and to the right, and one that no
/// field has goes to the column of that name.
#[test]
fn a_search_brings_its_field_into_view() {
    let name = |c: usize| format!("column{c}");
    let row = |i: usize| {
        (0..100)
            .map(move |c| format!("r{i}c{c}!"))
            .collect::<Vec<_>>()
    };
    let mut text = (0..100).map(name).collect::<Vec<_>>().join(",") + "\n";
    (0..300).for_each(|i| text += &(row(i).join(",") + "\n"));
    let mut view = view(&text);
    assert!(search(&mut view, "r250c77!", false));
    let screen = draw(&view, 60, 10).join("\n");
    assert!(
        screen.contains("column77") && screen.contains("r250c77!"),
        "{screen}"
    );
    assert!(search(&mut view, "COLUMN42", false));
    assert_eq!(table(&mut view).cell(), (250, 42));
}

/// A line of the file and the reader's row find each other.
#[test]
fn a_row_is_found_by_its_line_of_the_file() {
    let mut view = view("a,b\n1,\"x\ny\"\n\n2,z\n");
    for (line, row) in [(0, 0), (1, 0), (2, 0), (4, 1), (99, 1)] {
        table(&mut view).go_to_line(line, 0);
        assert_eq!(table(&mut view).cell().0, row, "line {line}");
    }
    assert_eq!(table(&mut view).line(), 4);
}

/// The file changed: the reader stays on their record if it is still there,
/// and on its row if not.
#[test]
fn a_table_read_again_stays_on_its_record() {
    let mut old = view(&many(50));
    table(&mut old).go_to(30, 1);
    let above = many(50).replacen("1,name 1\n", "x,y\nx,z\n1,name 1\n", 1);
    let edited = many(50).replace("31,name 31\n", "31,other\n");
    for (text, row) in [(above, 32), (edited, 30), (many(10), 9)] {
        let mut new = view(&text);
        new.go_on_from(&old);
        assert_eq!(table(&mut new).cell(), (row, 1));
    }
    let mut new = view(&many(50));
    new.go_on_from(&view("id,name\n"));
    assert_eq!(table(&mut new).cell(), (0, 0), "the first row has come");
}

/// The memory counted for a table is its text and little more.
#[test]
fn a_table_takes_little_more_memory_than_its_file() {
    let text = many(100_000);
    let held = view(&text).held();
    assert!((text.len()..text.len() * 3 / 2).contains(&held), "{held}");
}

/// One who wants only the text is told the key for it where there is room.
#[test]
fn the_edge_names_the_key_for_the_text() {
    let mut view = view(&many(1200));
    view.full_width = false;
    assert!(draw(&view, 80, 20).join("\n").contains("m: as text"));
    let narrow = draw(&view, 40, 20).join("\n");
    assert!(
        narrow.contains("row 1/1200 · col 1/2") && !narrow.contains("m: as"),
        "{narrow}"
    );
}

/// A search that has to look into every row makes no reader for each: that
/// held the keys for seconds in a file of 20 MB.
#[test]
fn a_search_in_every_row_makes_few_readers() {
    let mut view = view(&(many(3) + &"7,\"last, first\"\n".repeat(5000)));
    for (query, found) in [
        ("first\",", false),
        ("7,", false),
        ("\"", false),
        ("T, F", true),
    ] {
        let readers = work::readers_during(|| {
            assert_eq!(search(&mut view, query, false), found, "{query}");
        });
        assert!(readers < 10, "{query}: {readers} readers");
    }
}

/// A quoted field so long that its quote was taken for one that nothing closes:
/// its lines are rows, which the title says, and the rows after it are right.
/// One not that long is whole, and nothing is said.
#[test]
fn a_very_long_quoted_field_is_whole_or_the_table_says_so() {
    for (lines, whole) in [(700_000, true), (2_500_000, false)] {
        let inside = "x,y\n".repeat(lines);
        let text = format!("a,b\n1,\"{inside}\"\n2,z\n3,w\n");
        let mut view = view_in_parts(&text, 1 << 20);
        assert_eq!(view.title.contains("open quote"), !whole, "{lines} lines");
        let said = view.flash.clone().unwrap_or_default();
        assert_eq!(said.contains("from row 1 on"), !whole, "{said}");
        assert_eq!(table(&mut view).rows() == 3, whole);
        table(&mut view).go_to(0, 1);
        let field = table(&mut view).field();
        assert_eq!(field, if whole { inside } else { "\"x".to_owned() });
        table(&mut view).go_to_last_row();
        assert_eq!(table(&mut view).row_as_written(), "3,w");
        table(&mut view).move_rows(-1);
        assert_eq!(table(&mut view).row_as_written(), "2,z");
    }
}

/// After too many quotes that nothing closes, the lines are read without any,
/// so a comma in quotes parts two cells. The title says from which row on.
#[test]
fn many_open_quotes_part_later_cells_and_the_table_says_so() {
    // Whatever is open at the last line still is after it.
    for (open, cells) in [(16, vec!["9", "a,b"]), (17, vec!["9", "\"a", "\"b"])] {
        let text = "5\",foo,\"bar\n".repeat(open) + "9,\"a,\"b\n";
        let text = format!("id,note,more\n{text}");
        let mut view = view(&text);
        table(&mut view).go_to_last_row();
        let fields = table(&mut view).fields(open + 1);
        assert_eq!(
            fields.iter().collect::<Vec<_>>(),
            cells,
            "{open} open quotes"
        );
        assert_eq!(view.title.contains("open quote"), open > 16);
        let said = view.flash.clone().unwrap_or_default();
        assert_eq!(said.contains("from row 17 on"), open > 16, "{said}");
    }
}

/// The message starts with what may be wrong and where, as a narrow screen
/// cuts its end, and claims no more than that a quote may be open.
#[test]
fn an_open_quotes_message_starts_with_the_row() {
    let view = view(&("a,b\n".to_owned() + &"5\",foo,\"bar\n".repeat(17)));
    assert_eq!(
        view.flash.as_deref(),
        Some("cells from row 17 on may be split wrongly: a quote may be open")
    );
}
