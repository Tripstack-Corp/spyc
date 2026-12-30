//! The outline beside a markdown file, by keys and mouse, as the drawn frame
//! shows it.

use super::clicks::{click, drawn, listing, mouse};
use super::*;
use crate::app::file_ops::PagerDest;
use crate::ui::pager::panel::TEXT_KEEPS;
use crossterm::event::{MouseButton, MouseEventKind};
use ratatui::buffer::Buffer;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A page of five headings, each paragraph a row or two that starts with its
/// section's name and its number.
fn page() -> String {
    let words = "one two three four five six seven eight nine ten ".repeat(3);
    let part = |name: &str, n: usize| -> String {
        let each = |i| format!("{name}{i} {words}\n\n");
        (0..n).map(each).collect()
    };
    [
        "# Guide\n\nThe start.\n\n## Alpha\n\n".to_string(),
        part("alpha", 20),
        "### Deep\n\n".to_string(),
        part("deep", 20),
        "## Beta\n\n".to_string(),
        part("beta", 30),
        "## Omega\n\nThe end.\n".to_string(),
    ]
    .concat()
}

/// An app 140 columns wide with the mouse on, and `guide.md` open over it.
fn with_page(test: impl FnOnce(&mut App, &Path)) {
    listing(|app, work| {
        app.view.term_size = (140, 30);
        let path = work.join("guide.md");
        std::fs::write(&path, page()).unwrap();
        open(app, &path);
        test(app, &path);
    });
}

fn open(app: &mut App, path: &Path) {
    let dest = PagerDest::Overlay { scroll: None };
    // Laid out for a window of 80 columns, so that this one lays it out again.
    let width = crate::ui::pager::centered_body_width(80);
    app.open_file_now(path, Some(width), dest);
    app.recompute_focus();
    settle(app);
}

/// Draw, and take in what a frame had workers do, until nothing is left.
pub(super) fn settle(app: &mut App) {
    let mut patience = crate::patience::Patience::new("the page to be laid out");
    // What a worker lands may ask for another, so one quiet pass isn't the end.
    let mut quiet = 0;
    while quiet < 2 {
        drawn(app);
        let works = |app: &App| app.runtime.cooking.any() || app.runtime.preview.reloading;
        let before = works(app);
        let changed =
            app.drain_pager_stream() | app.settle_outlines() | app.apply_preview_reloads();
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

pub(super) fn press(app: &mut App, keys: &str) -> Vec<Effect> {
    let mut effects = Vec::new();
    for c in keys.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '\t' => KeyCode::Tab,
            '\x1b' => KeyCode::Esc,
            c => KeyCode::Char(c),
        };
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        effects.extend(app.handle_key(key).unwrap());
        app.recompute_focus();
        settle(app);
    }
    effects
}

fn pager(app: &App) -> &PagerView {
    app.view.project().pager.as_ref().expect("a pager is open")
}

fn row(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

/// The pager's rows as drawn: the text, and the outline's entry beside it
/// where there is one. No text of these pages has a `│`.
fn rows(app: &mut App) -> Vec<(String, Option<String>)> {
    let buf = drawn(app);
    let cells = |y| -> Option<(String, Option<String>)> {
        let row = row(&buf, y);
        let parts: Vec<&str> = row.split('│').map(str::trim_end).collect();
        match parts[..] {
            [_, text, _] => Some((text.to_string(), None)),
            [_, text, entry, _] => Some((text.to_string(), Some(entry.to_string()))),
            _ => None,
        }
    };
    (0..buf.area.height).filter_map(cells).collect()
}

/// The outline's entries as drawn, none if it isn't.
fn outline(app: &mut App) -> Vec<String> {
    let entries = rows(app).into_iter().filter_map(|(_, entry)| entry);
    entries.filter(|entry| !entry.is_empty()).collect()
}

/// The first row of the text, without its line number.
fn top(app: &mut App) -> String {
    let (text, _) = rows(app).swap_remove(0);
    let text = text.trim_start();
    let text = text.trim_start_matches(|c: char| c.is_ascii_digit());
    text.trim_start().to_string()
}

/// The entry the outline marks, and whether as its cursor.
fn marked(app: &mut App) -> Option<(String, bool)> {
    let buf = drawn(app);
    let theme = &app.view.theme;
    (0..buf.area.height).find_map(|y| {
        let row = row(&buf, y);
        let (before, entry) = row.rsplit_once('│')?.0.rsplit_once('│')?;
        let x = u16::try_from(before.chars().count()).unwrap() + 2;
        let bg = buf[(x, y)].bg;
        let cursor = bg == theme.cursor_bg;
        let marked = (cursor || bg == theme.cursor_bg_dim) && !entry.trim().is_empty();
        marked.then(|| (entry.trim().to_string(), cursor))
    })
}

fn section(app: &mut App) -> String {
    marked(app).expect("a section is marked").0
}

/// The outline's edge, as drawn on the first row of the pager.
fn edge(app: &mut App) -> (u16, u16) {
    let buf = drawn(app);
    let at = |y| {
        let row = row(&buf, y);
        let bars: Vec<usize> = (row.chars().enumerate())
            .filter_map(|(x, c)| (c == '│').then_some(x))
            .collect();
        (bars.len() == 3).then(|| (u16::try_from(bars[1]).unwrap(), y))
    };
    (0..buf.area.height)
        .find_map(at)
        .expect("an outline is drawn")
}

fn right_edge(app: &mut App) -> u16 {
    let y = edge(app).1;
    let row = row(&drawn(app), y);
    let last = row.chars().enumerate().filter(|(_, c)| *c == '│').last();
    u16::try_from(last.unwrap().0).unwrap()
}

/// Where the outline has `name`.
fn entry(app: &mut App, name: &str) -> (u16, u16) {
    let (x, first) = edge(app);
    let found = outline(app).iter().position(|entry| entry.trim() == name);
    let down = found.unwrap_or_else(|| panic!("{name} is not in the outline"));
    (x + 3, first + u16::try_from(down).unwrap())
}

/// The longest row of text, less its number.
fn widest(app: &mut App) -> usize {
    let text = rows(app).into_iter().map(|(text, _)| text.chars().count());
    text.max().unwrap()
}

/// A markdown file opens with its headings beside it, each as deep as it is.
#[test]
fn a_markdown_file_opens_with_its_outline() {
    with_page(|app, _| {
        let shown = outline(app);
        assert_eq!(
            shown,
            [" Guide", "   Alpha", "     Deep", "   Beta", "   Omega"]
        );
        assert!(top(app).contains("Guide"));
        assert_eq!(right_edge(app) - edge(app).0, 37, "30% of 124");
        assert!(widest(app) > 75, "the text has the rest");
    });
}

/// Its last heading can't get to the top row, so the end of the file marks it:
/// by `G`, by the wheel and after the page is laid out in another width. The
/// keys go on from there.
#[test]
fn the_end_of_the_file_marks_the_last_heading() {
    with_page(|app, _| {
        press(app, "G");
        assert!(!top(app).contains("Omega"), "premise");
        assert_eq!(section(app), "Omega");
        press(app, "<<");
        assert_eq!(section(app), "Omega", "wider text");
        press(app, "[[");
        assert_eq!(section(app), "Beta");
        press(app, "Gk");
        assert_eq!(section(app), "Beta", "a row above the end");
        let at = (10, edge(app).1 + 3);
        mouse(app, MouseEventKind::ScrollDown, at);
        assert_eq!(section(app), "Omega", "by the wheel");
        press(app, "gg");
        assert_eq!(section(app), "Guide");
    });
}

/// The section on the top row is marked, whatever brought it there, and at the
/// end of the file the last one.
#[test]
fn the_section_being_read_is_marked_however_one_gets_there() {
    with_page(|app, _| {
        assert_eq!(marked(app), Some(("Guide".to_string(), false)));
        press(app, "]]");
        assert_eq!(section(app), "Alpha");
        press(app, "    ");
        assert_eq!(section(app), "Deep", "a page down");
        press(app, "/beta4\n");
        assert_eq!(section(app), "Beta", "a search");
        press(app, "g");
        assert_eq!(section(app), "Guide", "the top");
        press(app, ":90\n");
        assert_eq!(section(app), "Deep", "a line");
        press(app, "G");
        assert_eq!(section(app), "Omega", "the end, whose top row is Beta's");
        press(app, "g");
        let text = (10, 10);
        for _ in 0..8 {
            mouse(app, MouseEventKind::ScrollDown, text);
        }
        assert_eq!(section(app), "Alpha", "the wheel");
    });
}

/// `]]` steps to the last headings too, which can't be on the top row.
#[test]
fn the_last_heading_is_marked_once_gone_to() {
    with_page(|app, _| {
        for name in ["Alpha", "Deep", "Beta", "Omega"] {
            press(app, "]]");
            assert_eq!(section(app), name);
        }
        press(app, "[[");
        assert_eq!(section(app), "Beta");
        press(app, "]]");
        press(app, "k");
        assert_eq!(section(app), "Beta", "the reader moved off it");
    });
}

/// `Tab` gives the outline the keys, where `j` and `k` show each section at
/// once, and `Enter` gives them back to the text there.
#[test]
fn the_outline_takes_the_keys_and_gives_them_back() {
    with_page(|app, _| {
        press(app, "\t");
        assert_eq!(marked(app), Some(("Guide".to_string(), true)));
        press(app, "jj");
        assert_eq!(marked(app), Some(("Deep".to_string(), true)));
        assert!(top(app).contains("Deep"), "{}", top(app));
        press(app, "k");
        assert!(top(app).contains("Alpha"), "{}", top(app));
        press(app, "G");
        assert_eq!(section(app), "Omega");
        press(app, "g");
        assert_eq!(section(app), "Guide");
        press(app, "jjj\n");
        assert_eq!(marked(app), Some(("Beta".to_string(), false)));
        assert!(top(app).contains("Beta"), "{}", top(app));
        press(app, "jj");
        assert!(top(app).starts_with("beta0"), "`j` scrolls the text again");
        press(app, "\t\t");
        assert!(!marked(app).unwrap().1, "`Tab` gives them back too");
    });
}

/// `q` and `Esc` close the pager from the outline as from the text, and the
/// page comes back with the text in charge.
#[test]
fn q_and_esc_close_the_pager_from_the_outline() {
    for close in ["q", "\x1b"] {
        with_page(|app, path| {
            press(app, "\tj");
            press(app, close);
            assert!(app.view.project().pager.is_none(), "{close:?}");
            open(app, path);
            assert!(!marked(app).unwrap().1, "{close:?}");
        });
    }
}

/// `O` hides the outline and the text takes its room; the choice holds for the
/// next file too.
#[test]
fn o_hides_the_outline_until_o_shows_it() {
    with_page(|app, path| {
        press(app, "]]jj");
        let (before, narrow) = (top(app), widest(app));
        press(app, "O");
        assert_eq!(outline(app), Vec::<String>::new());
        assert!(widest(app) > narrow + 15, "the text is laid out wider");
        assert!(before.starts_with("alpha0"), "premise: {before}");
        assert!(top(app).starts_with("alpha0"), "at the same place");
        press(app, "q");
        open(app, path);
        assert!(outline(app).is_empty(), "the next file is without it too");
        press(app, "O");
        assert_eq!(outline(app).len(), 5);
        assert!(widest(app) <= narrow, "the text is laid out narrower");
    });
}

/// `<` and `>` and a drag of the edge set the width, which holds for the next
/// file too. Neither takes it past what it can be.
#[test]
fn the_outline_is_as_wide_as_it_is_set() {
    with_page(|app, path| {
        let width = |app: &mut App| right_edge(app) - edge(app).0;
        assert_eq!(width(app), 37);
        press(app, ">");
        assert_eq!(width(app), 41);
        press(app, "<<<<<<");
        assert_eq!(width(app), 24, "no narrower");
        let (x, y) = edge(app);
        mouse(app, MouseEventKind::Down(MouseButton::Left), (x, y));
        mouse(
            app,
            MouseEventKind::Drag(MouseButton::Left),
            (x - 10, y + 3),
        );
        assert_eq!(width(app), 34, "the edge is under the pointer");
        mouse(app, MouseEventKind::Up(MouseButton::Left), (x - 10, y + 3));
        settle(app);
        assert!(pager(app).visual.is_none(), "no text is selected");
        let wrapped = widest(app);
        assert!(wrapped < 100, "the text gave way: {wrapped}");
        press(app, "q");
        open(app, path);
        assert_eq!(width(app), 34, "for the next file too");
        let (x, y) = edge(app);
        mouse(app, MouseEventKind::Down(MouseButton::Left), (x, y));
        mouse(app, MouseEventKind::Drag(MouseButton::Left), (5, y));
        mouse(app, MouseEventKind::Up(MouseButton::Left), (5, y));
        settle(app);
        assert_eq!(edge(app).0 - 8, TEXT_KEEPS, "the text keeps its columns");
    });
}

/// A click on a heading goes there.
#[test]
fn a_click_on_a_heading_goes_there() {
    with_page(|app, _| {
        let at = entry(app, "Beta");
        click(app, at);
        settle(app);
        assert_eq!(marked(app), Some(("Beta".to_string(), false)));
        assert!(top(app).contains("Beta"), "{}", top(app));
        press(app, "jj");
        assert!(top(app).starts_with("beta0"), "the text has the keys");
    });
}

/// The wheel over the outline moves its list and leaves the text.
#[test]
fn the_wheel_over_the_outline_moves_its_list() {
    listing(|app, work| {
        app.view.term_size = (140, 30);
        let path = work.join("many.md");
        let many: Vec<String> = (0..90).map(|i| format!("# Part {i}\n\ntext\n")).collect();
        std::fs::write(&path, many.join("\n")).unwrap();
        open(app, &path);
        let (x, y) = edge(app);
        assert_eq!(outline(app)[0], " Part 0");
        for _ in 0..5 {
            mouse(app, MouseEventKind::ScrollDown, (x + 4, y + 4));
        }
        assert_eq!(outline(app)[0], " Part 5");
        assert!(top(app).contains("Part 0"), "the text stays");
        for _ in 0..200 {
            mouse(app, MouseEventKind::ScrollDown, (x + 4, y + 4));
        }
        assert_eq!(outline(app).last().unwrap(), " Part 89");
        press(app, "j");
        assert_eq!(section(app), "Part 0", "the section read is back in view");
        press(app, "G");
        assert!(
            section(app).starts_with("Part 8"),
            "and as the text scrolls"
        );
    });
}

/// A drag from the text over the outline takes the text alone.
#[test]
fn a_drag_over_the_outline_copies_the_text_alone() {
    with_page(|app, _| {
        let (x, y) = edge(app);
        mouse(app, MouseEventKind::Down(MouseButton::Left), (20, y));
        mouse(app, MouseEventKind::Drag(MouseButton::Left), (x + 5, y + 4));
        let effects = mouse(app, MouseEventKind::Up(MouseButton::Left), (x + 5, y + 4));
        let text = match &effects[..] {
            [Effect::CopyToPagerClipboard { text, .. }] => text.clone(),
            _ => panic!("nothing is copied"),
        };
        assert!(text.contains("The start."), "{text}");
        assert!(!text.contains("Deep") && !text.contains('│'), "{text}");
        app.view.project_mut().pager.as_mut().unwrap().visual = None;
        let all = press(app, "y");
        let whole = all.iter().find_map(|effect| match effect {
            Effect::CopyToPagerClipboard { text, .. } => Some(text.clone()),
            _ => None,
        });
        assert!(
            whole.unwrap().ends_with(page().trim_end()),
            "`y` is the file"
        );
    });
}

/// Where the text would get too narrow there is no outline, and a wider
/// window brings it back with the reader where they were.
#[test]
fn a_narrow_window_hides_the_outline() {
    with_page(|app, _| {
        press(app, "]]]]]]");
        assert_eq!(section(app), "Beta");
        press(app, "\t");
        app.handle_resize(80, 30);
        settle(app);
        assert_eq!(outline(app), Vec::<String>::new());
        assert!(top(app).contains("Beta"), "{}", top(app));
        press(app, "j");
        assert!(!top(app).contains("Beta"), "`j` is the text's");
        press(app, "k\t");
        assert!(pager(app).flash.is_some(), "`Tab` says why nothing happens");
        app.handle_resize(140, 30);
        settle(app);
        assert_eq!(section(app), "Beta");
        assert!(top(app).contains("Beta"), "{}", top(app));
    });
}

/// A file without headings has no outline, nor has a markdown file's source.
#[test]
fn there_is_no_outline_without_headings_to_show() {
    listing(|app, work| {
        app.view.term_size = (140, 30);
        for (name, text) in [("plain.md", "only\n\ntext\n"), ("a.txt", "# not one\n")] {
            let path = work.join(name);
            std::fs::write(&path, text).unwrap();
            open(app, &path);
            assert!(outline(app).is_empty(), "{name}");
            for key in ["O", "\t", "<", ">"] {
                press(app, key);
                assert!(pager(app).flash.is_some(), "{name}: {key:?} says why");
            }
            press(app, "q");
        }
    });
    with_page(|app, _| {
        press(app, "\tm");
        assert!(outline(app).is_empty(), "the source");
        press(app, "j");
        press(app, "m");
        assert_eq!(outline(app).len(), 5, "the rendered page again");
        assert!(!marked(app).unwrap().1, "the text has the keys");
    });
}

/// With sections folded the outline lists them still. Going to one that a fold
/// hides opens it; passing over it doesn't.
#[test]
fn a_folded_section_is_still_in_the_outline() {
    with_page(|app, _| {
        press(app, "]]za");
        assert_eq!(section(app), "Alpha");
        assert_eq!(outline(app).len(), 5);
        let folded = pager(app).lines.len();
        press(app, "\tj");
        assert_eq!(section(app), "Deep");
        assert!(
            top(app).contains("Alpha"),
            "the fold that holds it is shown"
        );
        assert_eq!(pager(app).lines.len(), folded);
        press(app, "\n");
        assert!(top(app).contains("Deep"), "{}", top(app));
        assert!(pager(app).lines.len() > folded, "it is open");
        press(app, "zM");
        assert_eq!(pager(app).lines.len(), 1);
        let at = entry(app, "Omega");
        click(app, at);
        settle(app);
        assert_eq!(section(app), "Omega");
        let shown: Vec<String> = pager(app).lines.iter().map(ToString::to_string).collect();
        assert!(shown.iter().any(|l| l.contains("Omega")), "{shown:?}");
    });
}

/// The folds and the place hold as the text is laid out for another width.
#[test]
fn a_new_width_keeps_the_folds_and_the_place() {
    with_page(|app, _| {
        press(app, "]]]]za]]jj");
        let before = top(app);
        assert!(before.starts_with("beta0"), "premise: {before}");
        let folds = |app: &App| {
            let lines = pager(app).lines.iter();
            lines.filter(|l| l.to_string().contains('\u{25b8}')).count()
        };
        assert_eq!(folds(app), 1);
        for size in [(180, 30), (110, 30), (80, 30), (140, 30)] {
            app.handle_resize(size.0, size.1);
            settle(app);
            assert_eq!(folds(app), 1, "{size:?}");
            assert!(top(app).starts_with("beta0"), "{size:?}");
        }
    });
}

/// A page kept in the buffer history, and one under the help, comes back with
/// its outline.
#[test]
fn a_page_come_back_to_has_its_outline() {
    with_page(|app, path| {
        press(app, "]]");
        press(app, "H");
        assert!(outline(app).is_empty(), "the help has none");
        press(app, "q");
        assert_eq!(section(app), "Alpha");

        let other = path.with_file_name("other.md");
        std::fs::write(&other, "# Other\n\ntext\n").unwrap();
        press(app, "q");
        open(app, &other);
        assert_eq!(outline(app), [" Other"]);
        press(app, "[b");
        assert_eq!(section(app), "Alpha");
    });
}

/// The split's preview: no outline in a narrow column, one in a wide one, and
/// it follows the file as it changes on disk.
#[test]
fn the_preview_has_an_outline_where_it_is_wide_enough() {
    listing(|app, work| {
        app.view.term_size = (220, 30);
        let path: PathBuf = work.join("guide.md");
        std::fs::write(&path, page()).unwrap();
        app.state.active_project_mut().vsplit = Some(crate::app::vsplit::opening_vsplit(
            crate::config::VsplitMode::FullHeight,
        ));
        app.show_preview_now(&path);
        settle(app);
        let names = |app: &mut App| -> bool {
            let buf = drawn(app);
            (0..30).any(|y| row(&buf, y).contains("│   Omega"))
        };
        assert!(names(app), "110 columns are enough");
        std::fs::write(&path, page().replace("Omega", "Last")).unwrap();
        app.kick_preview_reload();
        settle(app);
        assert!(!names(app), "the file has no such heading now");
        let buf = drawn(app);
        assert!((0..30).any(|y| row(&buf, y).contains("│   Last")));
        app.handle_resize(120, 30);
        settle(app);
        let buf = drawn(app);
        assert!(
            !(0..30).any(|y| row(&buf, y).contains("│   Last")),
            "60 aren't"
        );
    });
}

/// `[pager]` says whether it starts open and how wide.
#[test]
fn the_config_says_how_the_outline_starts() {
    listing(|app, work| {
        app.view.term_size = (200, 30);
        let path = work.join("guide.md");
        std::fs::write(&path, page()).unwrap();
        for (config, width) in [
            ("[pager]\noutline = false\n", None),
            ("[pager]\noutline_width = 15\n", Some(26)),
            ("", Some(53)),
        ] {
            let file = work.join("rc.toml");
            std::fs::write(&file, config).unwrap();
            let read = crate::config::Config::load_from(&[Some(&file)]).unwrap();
            app.state.active_project_mut().config.pager = read.pager;
            open(app, &path);
            let drawn = (!outline(app).is_empty()).then(|| right_edge(app) - edge(app).0);
            assert_eq!(drawn, width, "{config:?}");
            press(app, "q");
        }
    });
}

/// The line `n` last went to, as the text has it.
fn hit(app: &App) -> String {
    let view = pager(app);
    let line = view.current_hit_line().expect("a search is on");
    view.lines[line].to_string()
}

/// A page laid out again has the search on the hit it was on.
#[test]
fn another_width_keeps_the_search_on_its_hit() {
    with_page(|app, _| {
        press(app, "/beta1\nnn");
        let on = hit(app);
        assert!(on.starts_with("beta11"), "premise: {on}");
        for keys in ["O", "O", ">"] {
            press(app, keys);
            assert!(hit(app).starts_with("beta11"), "{keys}: {}", hit(app));
        }
        press(app, "n");
        assert!(hit(app).starts_with("beta12"), "{}", hit(app));
    });
}

/// The section of the hit a search goes to is the one marked, though the hit is
/// further down than the top row.
#[test]
fn a_search_marks_the_section_of_its_hit() {
    with_page(|app, _| {
        press(app, "/beta0\n");
        assert!(!top(app).contains("Beta"), "premise: {}", top(app));
        assert_eq!(section(app), "Beta");
        press(app, "j");
        assert_eq!(section(app), "Deep", "the top row's, once the text moves");
    });
}

/// A heading gone to out of a fold leaves a search on the lines that match.
#[test]
fn a_fold_opened_from_the_outline_keeps_the_search() {
    with_page(|app, _| {
        press(app, "]]za/beta4\n");
        let deep = entry(app, "Deep");
        click(app, deep);
        settle(app);
        press(app, "n");
        assert!(hit(app).starts_with("beta4"), "{}", hit(app));
    });
}

/// A page laid out for another width is gone back to where it was left.
#[test]
fn a_page_laid_out_again_is_gone_back_to_where_it_was_left() {
    with_page(|app, path| {
        press(app, "O]]]]jj");
        let left = top(app);
        assert!(left.starts_with("deep0"), "premise: {left}");
        press(app, "Oq");
        app.view.outline_by_hand = crate::app::pager_handler::OutlineByHand::default();
        open(app, path);
        assert_eq!(section(app), "Deep");
        assert!(top(app).starts_with("deep0"), "{}", top(app));
    });
}

/// `g` goes to the first heading from the text above it too.
#[test]
fn g_in_the_outline_goes_to_the_first_heading_from_above_it() {
    listing(|app, work| {
        app.view.term_size = (140, 30);
        let path = work.join("late.md");
        let lines = "text\n\n".repeat(60);
        std::fs::write(&path, format!("{lines}# First\n\n{lines}")).unwrap();
        open(app, &path);
        assert_eq!(marked(app), None);
        press(app, "\tg");
        assert_eq!(marked(app), Some(("First".to_string(), true)));
    });
}

/// A click on a heading ends the placing of a selection's start, whose cursor
/// would take the view back.
#[test]
fn a_click_on_a_heading_ends_a_placement() {
    with_page(|app, _| {
        press(app, "V");
        assert!(pager(app).is_placement(), "premise");
        let beta = entry(app, "Beta");
        click(app, beta);
        press(app, "j");
        assert_eq!(section(app), "Beta");
    });
}

/// Every row of a heading that wraps is its own to a click, `j` and `k` go by
/// heading, and `<` and `>` lay the headings out again.
#[test]
fn a_heading_that_wraps_is_one_heading() {
    listing(|app, work| {
        app.view.term_size = (140, 30);
        let path = work.join("long.md");
        let part = |i| {
            let body = "text\n\n".repeat(30);
            format!("# {i}. A heading with more words than its row has room for\n\n{body}")
        };
        std::fs::write(&path, (1..5).map(part).collect::<String>()).unwrap();
        open(app, &path);
        let two = [
            " 2. A heading with more words than",
            "    its row has room for",
        ];
        assert_eq!(outline(app)[2..4], two);
        let (x, y) = edge(app);
        for (row, number) in [(3, "2."), (6, "4."), (2, "2."), (5, "3."), (1, "1.")] {
            click(app, (x + 6, y + row));
            settle(app);
            assert!(section(app).starts_with(number), "row {row}");
            assert!(top(app).contains(number), "row {row}: {}", top(app));
        }
        press(app, "\tj");
        assert!(section(app).starts_with("2."), "{}", section(app));
        press(app, "j");
        assert!(section(app).starts_with("3."), "{}", section(app));
        press(app, "k");
        assert!(section(app).starts_with("2."), "{}", section(app));
        press(app, "G");
        assert!(section(app).starts_with("4."), "{}", section(app));
        press(app, "g<<<<");
        assert_eq!(
            outline(app)[..3],
            [
                " 1. A heading with more",
                "    words than its row",
                "    has room for"
            ]
        );
        app.handle_resize(160, 30);
        press(app, ">>>>>>>>>>");
        assert_eq!(outline(app).len(), 4, "a row for each");
    });
}
