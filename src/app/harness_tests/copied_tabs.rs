//! A copy from a pager has the file's tabs in it, whatever cells they are
//! drawn as: from `y`, `V`, `^v` and a drag, in a file, a `:grep` and the git
//! views, each pressed as keys or dragged with the mouse over a drawn frame.

use super::clicks::{drawn, listing, mouse};
use super::*;
use crate::git::test_support::run_git;
use crossterm::event::{MouseButton, MouseEventKind};
use std::path::Path;

const MAKEFILE: &str = "all: tidy\n\tgo build\t./...\n日本\tx\n\n\t\ttwice\n";

fn view(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager")
}

/// `text` in a file called `name`, open in the pager and drawn.
fn paged(app: &mut App, work: &Path, name: &str, text: &str) {
    let path = work.join(name);
    std::fs::write(&path, text).unwrap();
    untitled(app);
    let view = app.build_pager_view_for_file(&path, None).expect("a view");
    app.set_pager(view);
    drawn(app);
}

/// Copies without the title above them.
fn untitled(app: &mut App) {
    let config = &mut app.state.active_project_mut().config;
    config.yank.include_pager_title = false;
}

fn copied(effects: &[Effect]) -> String {
    match effects {
        [Effect::CopyToPagerClipboard { text, .. }] => text.clone(),
        other => panic!("nothing is copied: {other:?}"),
    }
}

/// What the last of `keys` copies; `^` before a key is Ctrl.
fn press(app: &mut App, keys: &str) -> Vec<Effect> {
    let mut last = Vec::new();
    let mut keys = keys.chars();
    while let Some(c) = keys.next() {
        let press = if c == '^' {
            KeyEvent::new(KeyCode::Char(keys.next().unwrap()), KeyModifiers::CONTROL)
        } else {
            key(c)
        };
        last = app.handle_key(press).unwrap();
    }
    last
}

/// The cell of the text's `col` on the pager's `row`.
fn cell(app: &App, (col, row): (usize, u16)) -> (u16, u16) {
    let view = view(app);
    let area = view.last_content_area.get();
    let x = usize::from(area.x) + view.gutter_width() + col;
    (u16::try_from(x).unwrap(), area.y + row)
}

/// What a drag between two cells of the text copies.
fn dragged(app: &mut App, from: (usize, u16), to: (usize, u16)) -> String {
    let (from, to) = (cell(app, from), cell(app, to));
    mouse(app, MouseEventKind::Down(MouseButton::Left), from);
    mouse(app, MouseEventKind::Drag(MouseButton::Left), to);
    copied(&mouse(app, MouseEventKind::Up(MouseButton::Left), to))
}

/// The pager's text as drawn, a row each, a wide character's second cell left
/// out.
fn text_rows(app: &mut App, rows: u16) -> Vec<String> {
    let buf = drawn(app);
    let area = view(app).last_content_area.get();
    let left = cell(app, (0, 0)).0;
    (area.y..area.y + rows)
        .map(|y| {
            let mut row = String::new();
            let mut x = left;
            while x < area.right() {
                let symbol = buf[(x, y)].symbol();
                row.push_str(symbol);
                x += u16::try_from(crate::ui::display_width(symbol).max(1)).unwrap();
            }
            row.trim_end().to_owned()
        })
        .collect()
}

/// `y`, `Y` and a line selection give the file's own text, with its syntax
/// coloured or not.
#[test]
fn a_yank_has_the_files_tabs() {
    listing(|app, work| {
        for name in ["Makefile", "plain.unknown", "main.go"] {
            paged(app, work, name, MAKEFILE);
            let whole = MAKEFILE.trim_end_matches('\n');
            assert_eq!(copied(&press(app, "y")), whole, "{name}: y");
            assert_eq!(copied(&press(app, "Y")), whole, "{name}: Y");
            let recipe = copied(&press(app, "VjVy"));
            assert_eq!(recipe, "\tgo build\t./...", "{name}: V");
        }
    });
}

/// A file's tab reaches the next stop of eight, counted in characters. A
/// search for the spaces it is drawn as finds it.
#[test]
fn a_files_tabs_are_drawn_to_the_next_stop() {
    listing(|app, work| {
        paged(app, work, "Makefile", MAKEFILE);
        assert_eq!(
            text_rows(app, 5),
            [
                "all: tidy",
                "        go build        ./...",
                "日本      x",
                "",
                "                twice"
            ]
        );
        press(app, "/     x");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
            .unwrap();
        assert!(view(app).is_searched(), "{:?}", view(app).flash);
    });
}

/// A drag that starts or ends anywhere in a tab's cells takes the tab, once.
#[test]
fn a_drag_takes_a_tab_whole_wherever_it_starts_or_ends_in_it() {
    listing(|app, work| {
        paged(app, work, "Makefile", MAKEFILE);
        for start in [0, 3, 7] {
            let got = dragged(app, (start, 1), (9, 1));
            assert_eq!(got, "\tgo", "from {start}");
        }
        for end in [16, 20, 23] {
            let got = dragged(app, (11, 1), (end, 1));
            assert_eq!(got, "build\t", "to {end}");
        }
        assert_eq!(dragged(app, (2, 1), (5, 1)), "\t", "inside one");
        assert_eq!(dragged(app, (5, 1), (2, 1)), "\t", "and backwards");
        assert_eq!(dragged(app, (12, 4), (3, 4)), "\t\t", "over two");
        assert_eq!(
            dragged(app, (5, 0), (3, 1)),
            "tidy\n\t",
            "over a line's end"
        );
        // Past two wide characters: four cells, then the tab's six.
        assert_eq!(dragged(app, (2, 2), (10, 2)), "本\tx");
        assert_eq!(dragged(app, (0, 2), (4, 2)), "日本\t");
    });
}

/// The cells a tab wraps over are all the tab's.
#[test]
fn a_drag_over_a_wrapped_line_has_its_tabs() {
    listing(|app, work| {
        paged(app, work, "Makefile", "x\n");
        let width = usize::from(view(app).last_body_w.get());
        // The tab's cells are the row's last few and the first of the next.
        let before = width - width % 8;
        let (long, tail) = ("w".repeat(before), "\tend");
        let gap = width - before;
        assert!(gap > 0 && gap < 8, "premise: a tab over the edge, {gap}");
        paged(app, work, "Makefile", &format!("{long}{tail}\nnext\n"));
        assert_eq!(text_rows(app, 3)[1].trim_start(), "end");
        assert_eq!(dragged(app, (width - 1, 0), (10 - gap, 1)), "\tend");
        assert_eq!(dragged(app, (0, 1), (10 - gap, 1)), "\tend");
        assert_eq!(dragged(app, (before - 2, 0), (1, 1)), "ww\t");
    });
}

/// A block takes the characters drawn in its columns, a tab whole where it
/// crosses one, and its cursor steps by the cell.
#[test]
fn a_block_takes_the_tabs_it_crosses() {
    listing(|app, work| {
        let text = "\tone\n        two\na\tthree\n";
        paged(app, work, "table.txt", text);
        // From column 8, three wide, over the three rows.
        let right = "l".repeat(8);
        let got = copied(&press(app, &format!("^v{right}^vjjlly")));
        assert_eq!(got, "one\ntwo\nthr");
        let got = copied(&press(app, "^vllll^vjjllllly"));
        assert_eq!(got, "\ton\n    tw\n\tth", "from inside the tabs");
    });
}

/// A `:grep` hit's text is the file's line, and is drawn as it was.
#[test]
fn a_grep_hit_has_the_files_tabs() {
    listing(|app, work| {
        std::fs::write(work.join("Makefile"), "all:\n\tgo build\tneedle\u{1b}[0m\n").unwrap();
        untitled(app);
        app.open_grep_pager("needle");
        crate::patience::until(
            "the search to end",
            std::time::Duration::from_millis(5),
            || {
                app.drain_pager_stream();
                !view(app).streaming
            },
        );
        let got = copied(&press(app, "y"));
        assert_eq!(got, "Makefile:2:11: \tgo build\tneedle\u{1b}[0m");
        let row = text_rows(app, 1).remove(0);
        assert_eq!(row, "Makefile:2:11:     go build    needle^[[0m");
    });
}

/// The diff, a commit and the blame give a changed line with its tabs.
#[test]
fn the_git_views_copy_the_files_tabs() {
    listing(|app, work| {
        run_git(work, &["init", "-q", "--initial-branch=main"]);
        std::fs::write(work.join("notes.txt"), "all:\n\tgo vet\t./...\n").unwrap();
        run_git(work, &["add", "."]);
        run_git(work, &["commit", "-qm", "first"]);
        std::fs::write(work.join("notes.txt"), "all:\n\tgo build\t./...\n").unwrap();
        app.state.refresh_listing();
        app.state.update_repo_root(state::Side::Left, work);
        app.state.refresh_git_state();
        let at = app.state.cur().rows.iter().position(|row| {
            let name = row.path.file_name();
            name.is_some_and(|name| name == "notes.txt")
        });
        app.state.cur_mut().cursor.index = at.expect("listed");
        for (keys, line) in [
            ("gd", "\tgo build\t./..."),
            ("a commit", "\tgo vet\t./..."),
            ("gb", "\tgo vet\t./..."),
        ] {
            if keys == "a commit" {
                app.open_git_show_pager("HEAD");
            } else {
                press(app, keys);
            }
            app.land_git_view()
                .unwrap_or_else(|| panic!("{keys}: {:?}", app.flash_text()));
            drawn(app);
            let got = copied(&press(app, "Y"));
            assert!(got.contains(line), "{keys}: {got}");
            press(app, "q");
        }
    });
}

/// What a command printed keeps the tabs it printed.
#[test]
fn a_commands_output_has_its_tabs() {
    let lines = crate::app::util::buffer_to_lines(b"a\tb\n\x1b[32m\tgreen\x1b[0m\tc\n");
    let view = PagerView::new_styled("out", lines);
    assert_eq!(view.save_content().trim_end(), "a\tb\n\tgreen\tc");
}
