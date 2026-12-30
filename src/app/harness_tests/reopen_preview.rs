//! `^s r` opens the preview closed last on the right as it was (#2838): each
//! way to close one, by keys and mouse, and the view compared with the one
//! before.

use super::clicks::{click, drawn, drawn_at, listing, mouse};
use super::*;
use crate::ui::pager::PagerView;
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::buffer::{Buffer, Cell};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

const PAGE: &str = "guide.md";

/// A page of headings and long paragraphs, each of which starts with its
/// section's name and its number.
fn page() -> String {
    let words = "one two three four five six seven eight nine ten ".repeat(3);
    let part = |name: &str| -> String {
        let each = |i| format!("{name}{i} {words}\n\n");
        (0..20).map(each).collect()
    };
    let sections = ["Alpha", "Beta", "Gamma", "Delta"];
    let section = |name: &&str| format!("## {name}\n\n{}", part(&name.to_lowercase()));
    let body: String = sections.iter().map(section).collect();
    format!("# Guide\n\nThe start.\n\n{body}")
}

/// An app of `size` over a folder that holds the page, a second file and
/// `docs/`, with the page's preview open and the keyboard in the list.
fn with_preview(size: (u16, u16), test: impl FnOnce(&mut App, &Path)) {
    listing(|app, work| {
        std::fs::write(work.join(PAGE), page()).unwrap();
        std::fs::write(work.join("other.txt"), numbered(400)).unwrap();
        app.state.chdir(work).unwrap();
        app.view.term_size = size;
        on_row(app, PAGE);
        press(app, "^s |");
        assert!(preview(app).is_some(), "premise: ^s | opens the preview");
        test(app, work);
    });
}

fn numbered(lines: usize) -> String {
    let line = |i| format!("line {i:08} of a long file\n");
    (1..=lines).map(line).collect()
}

fn on_row(app: &mut App, name: &str) {
    let rows = &app.state.active_project().left.rows;
    let row = rows.iter().position(|row| row.path.ends_with(name));
    app.state.active_project_mut().left.cursor.index = row.expect(name);
}

/// Press each word of `keys`: `^s` is a chord with Ctrl, `Esc` and `Enter` are
/// those, and any other word is typed.
fn press(app: &mut App, keys: &str) {
    for word in keys.split(' ') {
        let codes: Vec<(KeyCode, KeyModifiers)> = match word {
            "Esc" => vec![(KeyCode::Esc, KeyModifiers::NONE)],
            "Enter" => vec![(KeyCode::Enter, KeyModifiers::NONE)],
            _ => match word.strip_prefix('^').and_then(|c| c.chars().next()) {
                Some(c) => vec![(KeyCode::Char(c), KeyModifiers::CONTROL)],
                None => word
                    .chars()
                    .map(|c| (KeyCode::Char(c), KeyModifiers::NONE))
                    .collect(),
            },
        };
        for (code, modifiers) in codes {
            let effects = app.handle_key(KeyEvent::new(code, modifiers)).unwrap();
            app.open_folders(effects);
            app.land_open_folders();
            app.recompute_focus();
            settle(app);
        }
    }
}

/// Draw, and take in what workers do, until nothing is left.
fn settle(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the preview to be in");
    // What a worker lands may ask for another, so one quiet pass isn't the end.
    let mut quiet = 0;
    while quiet < 2 {
        drawn(app);
        let works = |app: &App| app.runtime.cooking.any() || app.runtime.preview.reloading;
        let before = works(app);
        let changed = app.drain_pager_stream()
            | app.settle_outlines()
            | app.settle_table_searches()
            | app.apply_preview_reloads();
        app.settle_closed_views();
        if before || changed || works(app) {
            quiet = 0;
        } else {
            quiet += 1;
            continue;
        }
        patience.tick(|| "it never is".to_string());
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn preview(app: &App) -> Option<&PagerView> {
    app.view.project().right_pager.as_ref()
}

fn said(app: &App) -> &str {
    app.flash_text().unwrap_or_default()
}

/// The cells of the right column, row by row, with their colours. Panics where
/// it doesn't show.
fn right_column(app: &mut App) -> Vec<Vec<Cell>> {
    let buf: Buffer = drawn(app);
    let (width, height) = app.view.term_size;
    let area = ratatui::layout::Rect::new(0, 0, width, height);
    let right = app.frame_layout(area).right.expect("the split shows");
    let row = |y: u16| -> Vec<Cell> {
        let cells = (right.left()..right.right()).map(|x| buf[(x, y)].clone());
        cells.collect()
    };
    (right.top()..right.bottom()).map(row).collect()
}

/// All that a reader could tell a preview by.
#[derive(Debug, PartialEq)]
struct Look {
    file: Option<std::path::PathBuf>,
    lines: Vec<String>,
    scroll: usize,
    rendered: bool,
    folded: BTreeSet<usize>,
    wrap: bool,
    numbers: bool,
    split: Option<(u16, state::VsplitMode, state::Side)>,
    keys_in_it: bool,
    drawn: Vec<Vec<Cell>>,
}

fn look(app: &mut App) -> Look {
    settle(app);
    if let Some(view) = app.view.project_mut().right_pager.as_mut() {
        view.flash = None;
    }
    let drawn = right_column(app);
    let view = preview(app).expect("a preview is open");
    let fold = view.md_fold.as_ref();
    Look {
        file: view.source_path.clone(),
        lines: view.lines.iter().map(ToString::to_string).collect(),
        scroll: view.scroll,
        rendered: view.markdown_rendered,
        folded: fold.map_or_default(|fold| fold.folded.clone()),
        wrap: view.wrap,
        numbers: view.show_line_numbers,
        split: app
            .state
            .active_project()
            .vsplit
            .map(|v| (v.width_pct, v.mode, v.focus)),
        keys_in_it: app.right_column_focused(),
        drawn,
    }
}

/// The rows inside the box: its lower edge says how far down the file they are,
/// which changes with what is below.
fn inside(look: &Look) -> &[Vec<Cell>] {
    &look.drawn[1..look.drawn.len() - 1]
}

/// Assert field by field, since a whole frame says little when it differs.
#[track_caller]
fn same(now: &Look, before: &Look, way: &str) {
    assert_eq!(now.file, before.file, "{way}: the file");
    assert_eq!(now.scroll, before.scroll, "{way}: the place");
    assert_eq!(now.rendered, before.rendered, "{way}: m's side");
    assert_eq!(now.folded, before.folded, "{way}: the folds");
    assert_eq!(now.wrap, before.wrap, "{way}: the wrap");
    assert_eq!(now.numbers, before.numbers, "{way}: the line numbers");
    assert_eq!(now.split, before.split, "{way}: the split");
    assert_eq!(now.keys_in_it, before.keys_in_it, "{way}: the keyboard");
    assert_eq!(now.lines, before.lines, "{way}: the text");
    assert!(now == before, "{way}: the column is drawn otherwise");
}

fn is_closed(app: &App) -> bool {
    preview(app).is_none() && app.state.active_project().vsplit.is_none()
}

/// Turn the preview into one that is unlike a fresh one: folded, searched,
/// scrolled, wider and only as tall as the list.
fn make_it_ones_own(app: &mut App) {
    press(
        app,
        "^a l /beta Enter za /gamma1 Enter n n W ^a + ^a + ^a f",
    );
    let view = preview(app).unwrap();
    assert!(view.scroll > 0, "premise: it is scrolled");
    assert!(view.current_hit_line().is_some(), "premise: a hit is shown");
    let fold = view.md_fold.as_ref().unwrap();
    assert!(!fold.folded.is_empty(), "premise: a section is folded");
}

type Way = (&'static str, fn(&mut App));

/// The ways that leave the keyboard where it is until the preview is gone.
const WAYS: [Way; 7] = [
    ("q", |app| press(app, "q")),
    ("Esc", |app| press(app, "Esc")),
    ("^s | on the same file", |app| press(app, "^a h ^s |")),
    ("^s | on a folder", |app| {
        press(app, "^a h");
        on_row(app, "docs");
        press(app, "^s |");
    }),
    ("^a | on a folder", |app| {
        on_row(app, "docs");
        press(app, "^a |");
    }),
    ("the divider's menu", |app| {
        let (width, height) = app.view.term_size;
        let area = ratatui::layout::Rect::new(0, 0, width, height);
        let line = app.frame_layout(area).vdivider.expect("a divider");
        let at = (line.x, line.y + 1);
        mouse(app, MouseEventKind::Down(MouseButton::Right), at);
        let row = drawn_at(app, "vertical split: open / close");
        click(app, row);
    }),
    ("a click on close in the pager's menu", |app| {
        let (width, height) = app.view.term_size;
        let area = ratatui::layout::Rect::new(0, 0, width, height);
        let right = app.frame_layout(area).right.expect("a column");
        let at = (right.x + 4, right.y + 4);
        mouse(app, MouseEventKind::Down(MouseButton::Right), at);
        let row = drawn_at(app, "close the pager");
        click(app, row);
    }),
];

#[test]
fn each_way_to_close_a_preview_is_undone() {
    for (way, close) in WAYS {
        with_preview((140, 40), |app, _| {
            make_it_ones_own(app);
            // Where the keyboard is as it closes.
            if way.starts_with("^s |") {
                press(app, "^a h");
            }
            let before = look(app);
            close(app);
            assert!(is_closed(app), "{way}");
            // A menu's row says its key first.
            let closed = "preview closed (^s r opens it again)";
            assert!(said(app).ends_with(closed), "{way}: {}", said(app));
            press(app, "^s r");
            same(&look(app), &before, way);
        });
    }
}

/// `^s r` is refused while a second list has the preview's place. Closed after
/// it, that list is what opens again (`folder_opening::reopened`).
#[test]
fn a_preview_stays_closed_under_a_second_list() {
    with_preview((140, 40), |app, work| {
        app.open_second_commander_at(work);
        press(app, "^a h ^s r");
        assert_eq!(said(app), "right column has a commander (^s x to close)");
        assert!(preview(app).is_none(), "nothing changed");
        press(app, "^s x");
        assert!(is_closed(app));
        press(app, "^s r");
        app.land_open_folders();
        assert!(app.state.has_col(state::Side::Right), "{}", said(app));
        assert!(preview(app).is_none());
    });
}

/// An agent's list over the preview gives it back when closed, but the user's
/// own list in that one's place doesn't, and is what opens again.
#[test]
fn a_preview_under_an_agents_list_that_the_user_replaced_stays_closed() {
    with_preview((140, 40), |app, work| {
        app.open_second_commander_at_background(&work.join("docs"))
            .unwrap();
        app.open_second_commander_at(work);
        press(app, "^s x");
        assert!(is_closed(app));
        press(app, "^s r");
        app.land_open_folders();
        assert_eq!(app.state.col(state::Side::Right).listing.dir, work);
        assert!(preview(app).is_none());
    });
}

#[test]
fn nothing_changes_where_there_is_nothing_to_open() {
    with_preview((140, 40), |app, _| {
        let before = look(app);
        press(app, "^s r");
        assert_eq!(said(app), "a preview is open already");
        same(&look(app), &before, "a second ^s r");
        press(app, "^s | ^s r ^s r");
        assert_eq!(said(app), "a preview is open already");
        same(&look(app), &before, "a third ^s r");
    });
    listing(|app, _| {
        press(app, "^s r");
        assert_eq!(said(app), "nothing to open again");
        assert!(is_closed(app));
    });
}

#[test]
fn it_closes_and_opens_again_and_again() {
    with_preview((140, 40), |app, _| {
        make_it_ones_own(app);
        let before = look(app);
        for round in 0..3 {
            press(app, "q");
            assert!(is_closed(app), "{round}");
            press(app, "^s r");
            same(&look(app), &before, "again");
        }
    });
}

/// Only the last one closed is kept.
#[test]
fn the_one_closed_last_opens() {
    with_preview((140, 40), |app, work| {
        press(app, "^s |");
        on_row(app, "other.txt");
        press(app, "^s | ^a l 20G");
        press(app, "q ^s r");
        let file = preview(app).unwrap().source_path.clone();
        assert_eq!(file, Some(work.join("other.txt")));
        press(app, "q ^s r");
        let file = preview(app).unwrap().source_path.clone();
        assert_eq!(file, Some(work.join("other.txt")), "not the one before it");
    });
}

/// `m`'s source side, with the folds of the other side kept for the way back.
#[test]
fn the_source_side_stays_and_the_folds_behind_it() {
    with_preview((140, 40), |app, _| {
        press(app, "^a l /beta1 Enter za m jjjj");
        let before = look(app);
        assert!(!before.rendered, "premise: it shows the source");
        press(app, "q ^s r");
        same(&look(app), &before, "the source");
        press(app, "m");
        let turned = look(app);
        assert!(!turned.folded.is_empty(), "still folded");
        press(app, "q ^s r");
        same(&look(app), &turned, "the page");
    });
}

/// The window has another width by then: the page is laid out for it, and the
/// top row holds what it held.
#[test]
fn a_page_is_laid_out_for_the_width_it_opens_in() {
    for heading in [true, false] {
        with_preview((160, 40), |app, work| {
            if !heading {
                let text = page().replace("## ", "").replace("# ", "");
                std::fs::write(work.join(PAGE), text).unwrap();
                press(app, "^s | ^s |");
            }
            press(app, "^a l /gamma7 Enter");
            // The paragraph the top row is in, by the name it starts with.
            let top = |app: &App| {
                let view = preview(app).unwrap();
                let above = view.lines.range(..=view.scroll).rev();
                let mut names = above.filter_map(|line| {
                    let line = line.to_string();
                    let word = line.split_whitespace().next()?.to_owned();
                    word.ends_with(|c: char| c.is_ascii_digit()).then_some(word)
                });
                names.next().expect("a paragraph")
            };
            let hit = |app: &App| {
                let view = preview(app).unwrap();
                view.lines[view.current_hit_line().unwrap()].to_string()
            };
            let (was, longest) = (top(app), longest(app));
            assert!(hit(app).contains("gamma7"));
            press(app, "q");
            app.handle_resize(100, 40);
            press(app, "^s r");
            settle(app);
            assert!(self::longest(app) < longest, "it is laid out anew");
            assert_eq!(top(app), was, "headings: {heading}");
            assert!(hit(app).contains("gamma7"), "{heading}");
        });
    }
}

fn longest(app: &App) -> usize {
    let lines = preview(app).unwrap().lines.iter();
    lines.map(ratatui::text::Line::width).max().unwrap()
}

/// Too narrow for two columns, it does as `^s |` does: the split is open and
/// shows once there is room, and the list keeps the keyboard.
#[test]
fn in_a_narrow_window_the_list_keeps_the_keyboard() {
    with_preview((140, 40), |app, _| {
        press(app, "^a l q");
        app.handle_resize(38, 24);
        press(app, "^s r");
        assert!(app.state.active_project().vsplit.is_some());
        assert!(!app.right_column_focused(), "nothing shows there");
        app.handle_resize(140, 40);
        settle(app);
        right_column(app);
    });
}

/// A file written to since shows its new text, with the folds, the search and
/// the side it had.
#[test]
fn a_file_changed_meanwhile_shows_what_it_holds_now() {
    with_preview((140, 40), |app, work| {
        press(app, "^a l /beta1 Enter za /gamma1 Enter");
        let before = look(app);
        press(app, "q");
        let text = page() + "\nThe very end.\n";
        std::fs::write(work.join(PAGE), text).unwrap();
        press(app, "^s r");
        let now = look(app);
        assert!(now.lines.iter().any(|line| line.contains("The very end.")));
        assert_eq!(now.scroll, before.scroll, "the place");
        assert_eq!(now.folded, before.folded, "the folds");
        assert_eq!(now.split, before.split);
        assert!(preview(app).unwrap().current_hit_line().is_some());
        assert!(
            inside(&now) == inside(&before),
            "what was on the screen still is"
        );
    });
}

/// One not written to since keeps the very text it had: the file isn't read
/// again.
#[test]
fn a_file_left_alone_is_not_read_again() {
    with_preview((140, 40), |app, _| {
        on_row(app, "other.txt");
        press(app, "^s |");
        let text = |app: &App| std::ptr::from_ref(&preview(app).unwrap().lines[0]);
        let before = text(app);
        press(app, "^a l q ^s r");
        assert!(std::ptr::eq(text(app), before), "the text is a new one");
    });
}

/// So does an open preview whose file is saved.
#[test]
fn a_save_keeps_the_folds_and_the_search_of_an_open_preview() {
    with_preview((140, 40), |app, work| {
        press(app, "^a l /beta1 Enter za /gamma1 Enter W");
        let before = look(app);
        std::fs::write(work.join(PAGE), page() + "\nThe very end.\n").unwrap();
        app.kick_preview_reload();
        let now = look(app);
        assert!(now.lines.iter().any(|line| line.contains("The very end.")));
        assert_eq!(now.folded, before.folded, "the folds");
        assert_eq!(now.scroll, before.scroll, "the place");
        assert_eq!(now.wrap, before.wrap, "the wrap");
        assert!(
            inside(&now) == inside(&before),
            "what was on the screen still is"
        );
    });
}

/// One that is gone, or a folder by now, shows the text it had and says why.
#[test]
fn a_file_gone_meanwhile_shows_what_it_held() {
    for folder in [false, true] {
        with_preview((140, 40), |app, work| {
            press(app, "^a l /gamma1 Enter");
            let before = look(app);
            press(app, "q");
            std::fs::remove_file(work.join(PAGE)).unwrap();
            if folder {
                std::fs::create_dir(work.join(PAGE)).unwrap();
            }
            press(app, "^s r");
            let why = preview(app).unwrap().flash.clone().unwrap_or_default();
            assert!(why.contains("can't be read again"), "{folder}: {why:?}");
            same(&look(app), &before, "gone");
        });
    }
}

/// Each project has its own.
#[test]
fn each_project_opens_its_own() {
    with_preview((140, 40), |app, work| {
        let first = app.state.active;
        make_it_ones_own(app);
        let before = look(app);
        press(app, "q");
        let second = app.add_test_project(&work.join("docs"));
        app.switch_project(second);
        press(app, "^s r");
        assert_eq!(said(app), "nothing to open again");
        app.switch_project(first);
        press(app, "^s r");
        same(&look(app), &before, "the first project's");
    });
}

/// What every view the app keeps holds, in bytes.
fn held(app: &mut App) -> usize {
    let mut all = 0;
    app.view.each_pager(|view| all += view.held());
    all
}

/// A large text is let go of as its preview closes. `^s r` draws at once,
/// before the file is read, and the text comes back at its place with its
/// search.
#[test]
fn a_file_of_30_mb_is_let_go_of_and_read_again() {
    for name in ["big.log", "big.csv"] {
        listing(|app, work| {
            app.view.term_size = (140, 40);
            let row = |i| format!("{i:08},a cell of the long table,and one more\n");
            let text: String = (0..660_000).map(row).collect();
            assert!(text.len() > 30_000_000);
            std::fs::write(work.join(name), text).unwrap();
            app.state.chdir(work).unwrap();
            on_row(app, name);
            press(app, "^s |");
            press(app, "^a l :500000 Enter /00500123 Enter");
            let before = look(app);
            assert!(held(app) > 30_000_000, "premise: {name} is held");

            press(app, "q");
            assert!(held(app) < 1_000_000, "{name} is let go of");

            for key in [
                KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
                KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
            ] {
                app.handle_key(key).unwrap();
            }
            let view = preview(app).expect("it shows at once");
            assert_eq!(view.line_count(), 0, "{name} isn't read on the loop");
            right_column(app);
            same(&look(app), &before, name);
            press(app, "n");
            assert!(preview(app).is_some());
        });
    }
}

/// One let go of that can't be read again says so, and is tried again the next
/// time.
#[test]
fn a_large_file_gone_meanwhile_is_tried_again() {
    listing(|app, work| {
        app.view.term_size = (140, 40);
        let path = work.join("big.log");
        std::fs::write(&path, numbered(400_000)).unwrap();
        app.state.chdir(work).unwrap();
        on_row(app, "big.log");
        press(app, "^s | ^a l :300000 Enter /00300123 Enter");
        let before = look(app);
        press(app, "q");
        let aside = work.join("aside.log");
        std::fs::rename(&path, &aside).unwrap();
        press(app, "^s r");
        let view = preview(app).unwrap();
        let says =
            |line: &ratatui::text::Line<'_>| line.to_string().contains("can't be read again");
        assert!(view.lines.iter().any(says));
        press(app, "q");
        std::fs::rename(&aside, &path).unwrap();
        press(app, "^s r");
        same(&look(app), &before, "once it is back");
    });
}

/// With its preview left open, the watcher tells of the file once it is back,
/// which is then read again: at its place, with its search.
#[test]
fn a_large_file_that_comes_back_under_its_open_preview_is_at_its_place() {
    listing(|app, work| {
        app.view.term_size = (140, 40);
        let path = work.join("big.log");
        std::fs::write(&path, numbered(400_000)).unwrap();
        app.state.chdir(work).unwrap();
        on_row(app, "big.log");
        press(app, "^s | ^a l :300000 Enter /00300123 Enter");
        let before = look(app);
        press(app, "q");
        let aside = work.join("aside.log");
        std::fs::rename(&path, &aside).unwrap();
        press(app, "^s r");
        assert!(
            preview(app).unwrap().line_count() < 9,
            "premise: it is gone"
        );
        std::fs::rename(&aside, &path).unwrap();
        app.kick_preview_reload();
        same(&look(app), &before, "once it is back");
    });
}

/// So is one closed while it is still being read.
#[test]
fn a_file_closed_as_it_is_read_opens_again() {
    listing(|app, work| {
        app.view.term_size = (140, 40);
        std::fs::write(work.join("big.log"), numbered(100_000)).unwrap();
        app.state.chdir(work).unwrap();
        on_row(app, "big.log");
        let effects = app.apply(&Action::VsplitToggle).unwrap();
        app.open_folders(effects);
        app.land_open_folders();
        app.apply(&Action::VsplitToggle).unwrap();
        assert!(is_closed(app));
        press(app, "^s r");
        assert_eq!(preview(app).unwrap().lines.len(), 100_000);
    });
}

/// A window resized, a project gone from and back to or a save has the file read
/// again, while a large one is still on its way back. The reader is where they
/// were, with their search.
#[test]
fn a_large_file_read_twice_at_once_opens_at_its_place() {
    for name in ["big.log", "big.csv"] {
        listing(|app, work| {
            app.view.term_size = (140, 40);
            let row = |i| format!("{i:08},a cell of the long table,and one more\n");
            let text: String = (0..400_000).map(row).collect();
            std::fs::write(work.join(name), text).unwrap();
            app.state.chdir(work).unwrap();
            on_row(app, name);
            press(app, "^s |");
            press(app, "^a l :300000 Enter /00300123 Enter W");
            let before = look(app);
            press(app, "q");
            assert!(held(app) < 1_000_000, "premise: {name} is let go of");

            reopen_only(app);
            assert_eq!(preview(app).unwrap().line_count(), 0, "premise");
            app.kick_preview_reload();
            app.runtime.preview.landed.wait_for_one();
            assert!(app.apply_preview_reloads());
            same(&look(app), &before, name);
        });
    }
}

/// `^s r`, and nothing that a worker does.
fn reopen_only(app: &mut App) {
    for key in [
        KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
    ] {
        app.handle_key(key).unwrap();
    }
}

/// Its disk may not answer. The loop doesn't look at the file, the text is
/// there, and it closes and opens again meanwhile.
#[test]
fn a_disk_that_does_not_answer_holds_up_nothing() {
    with_preview((140, 40), |app, work| {
        make_it_ones_own(app);
        let before = look(app);
        press(app, "q");
        let slow = crate::fs::read_watch::ReadWatch::holding(&work.join(PAGE));
        reopen_only(app);
        slow.until_held();
        assert!(right_column(app) == before.drawn, "it shows at once");
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .unwrap();
        assert!(is_closed(app));
        reopen_only(app);
        assert!(right_column(app) == before.drawn, "it shows at once");
        assert_eq!(slow.reads_on_this_thread(), 0);
        slow.let_go();
        same(&look(app), &before, "once it has answered");
    });
}

/// Whatever the file is, on either side that `m` shows.
#[test]
fn each_kind_of_file_opens_again_as_it_was() {
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01".repeat(40);
    let row = |i| format!("{i},cell {i},\"a, b\"\n");
    let rows: String = (0..200).map(row).collect();
    let json = format!("{{\"a\":[{}1]}}", "1,".repeat(300));
    let kinds: [(&str, Vec<u8>); 8] = [
        ("shot.png", png),
        ("rows.csv", rows.into_bytes()),
        ("deep.json", json.into_bytes()),
        ("empty.txt", Vec::new()),
        ("latin.txt", b"caf\xe9 au lait\n".repeat(90)),
        ("long.txt", b"one long line ".repeat(2000)),
        ("code.rs", b"fn main() { let x = 1; }\n".repeat(90)),
        ("pkg.zip", b"PK\x03\x04\0\0\0\0".repeat(90)),
    ];
    for (name, bytes) in kinds {
        for turned in [false, true] {
            listing(|app, work| {
                app.view.term_size = (140, 40);
                std::fs::write(work.join(name), &bytes).unwrap();
                app.state.chdir(work).unwrap();
                on_row(app, name);
                press(app, "^s |");
                assert!(preview(app).is_some(), "premise: {name}: {}", said(app));
                press(app, if turned { "^a l m jjj" } else { "^a l jjj" });
                let before = look(app);
                press(app, "q ^s r");
                same(&look(app), &before, name);
            });
        }
    }
}

/// Cut shorter meanwhile, it shows its last lines rather than none.
#[test]
fn a_file_cut_short_meanwhile_shows_its_end() {
    for lines in [400, 700_000] {
        listing(|app, work| {
            app.view.term_size = (140, 40);
            let path = work.join("cut.log");
            std::fs::write(&path, numbered(lines)).unwrap();
            app.state.chdir(work).unwrap();
            on_row(app, "cut.log");
            press(app, "^s | ^a l G q");
            std::fs::write(&path, numbered(5)).unwrap();
            press(app, "^s r");
            let view = preview(app).unwrap();
            assert_eq!(view.line_count(), 5, "{lines}");
            let shown: String = right_column(app)
                .iter()
                .flatten()
                .map(ratatui::buffer::Cell::symbol)
                .collect();
            assert!(shown.contains("line 00000005"), "{lines}: {shown}");
        });
    }
}

fn text_of(app: &mut App) -> String {
    let buf = drawn(app);
    let row = |y| -> String {
        let cells = (0..buf.area.width).map(|x| buf[(x, y)].symbol());
        cells.collect::<String>().trim_end().to_owned()
    };
    (0..buf.area.height).map(row).collect::<Vec<_>>().join("\n")
}

#[test]
fn snapshots_of_one_closed_and_opened_again() {
    for size in [(80, 24), (120, 40)] {
        with_preview(size, |app, _| {
            // The temporary folder's name is in the status row, so the drawn
            // rows start below it.
            let below = |text: String| text.split_once('\n').unwrap().1.to_owned();
            press(app, "^a l /beta1 Enter q");
            let closed = below(text_of(app));
            press(app, "^s r");
            let open = below(text_of(app));
            let name = format!("reopen_preview_{}x{}", size.0, size.1);
            insta::assert_snapshot!(name, format!("{closed}\n\n{open}"));
        });
    }
}
