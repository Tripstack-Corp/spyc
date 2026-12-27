//! A view whose lines have tabs is drawn, scrolled, pointed at and painted as
//! one whose lines have the spaces they stand for, and copied as the tabs.

use super::super::tabs_as_spaces;
use super::*;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::{Terminal, backend::TestBackend};

const TEXT: &[&str] = &[
    "all:\ttidy",
    "\tgo build\t./...",
    "日本\tx\t漢字\ty",
    "a\u{202E}\tb\u{200B}\t\tc",
    "\t👨\u{200D}👩\u{200D}👧\te\u{301}\t",
    "",
    "12345678\t12345678901234567\tend of a line that wraps\tin\tany\twidth",
    "\t\t\t",
    "ends\t\r",
];

fn drawn(view: &PagerView, w: u16, h: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    let theme = Theme::default();
    let area = Rect::new(0, 0, w, h);
    let draw = |f: &mut ratatui::Frame<'_>| super::super::render(f, area, view, &theme);
    terminal.draw(draw).unwrap();
    terminal.backend().buffer().clone()
}

/// The lines with their tabs, and the same with spaces for them.
fn both() -> [PagerView; 2] {
    let tabbed: Vec<String> = TEXT.iter().map(|s| (*s).to_owned()).collect();
    let spaced = tabbed.iter().map(|s| tabs_as_spaces(s, TabStops::Line(8)));
    let spaced = PagerView::new_plain("f", spaced.collect());
    let mut tabbed = PagerView::new_plain("f", tabbed);
    tabbed.tab_stops = Some(TabStops::Line(8));
    [tabbed, spaced].map(|mut view| {
        view.full_width = true;
        view
    })
}

#[test]
fn tabs_are_drawn_scrolled_and_pointed_at_as_their_spaces() {
    for wrap in [true, false] {
        for w in [3, 5, 9, 12, 17, 30, 80] {
            let [mut tabbed, mut spaced] = both();
            for scroll in 0..TEXT.len() {
                for view in [&mut tabbed, &mut spaced] {
                    view.wrap = wrap;
                    view.scroll = scroll;
                }
                let case = format!("wrap {wrap}, {w} wide, from {scroll}");
                assert_eq!(drawn(&tabbed, w, 12), drawn(&spaced, w, 12), "{case}");
                for (x, y) in (0..w).flat_map(|x| (0..12).map(move |y| (x, y))) {
                    let hits = [&tabbed, &spaced].map(|view| view.hit_test(x, y));
                    assert_eq!(hits[0], hits[1], "{case}: {x}, {y}");
                }
                assert_eq!(tabbed.scroll_max(12), spaced.scroll_max(12), "{case}");
                assert_eq!(tabbed.scroll_max(2), spaced.scroll_max(2), "{case}");
            }
        }
    }
}

/// The cursor placed for a selection moves over the same cells and is drawn
/// on the same one.
#[test]
fn a_cursor_moves_over_a_tabs_cells() {
    let [mut tabbed, mut spaced] = both();
    let steps: [fn(&mut PagerView); 7] = [
        |v| v.placement_move(0, 1, 12),
        |v| v.placement_move(1, 0, 12),
        PagerView::placement_word_forward,
        PagerView::placement_line_end,
        |v| v.placement_move(0, -3, 12),
        PagerView::placement_word_backward,
        PagerView::placement_line_start,
    ];
    tabbed.enter_placement();
    spaced.enter_placement();
    for step in steps.iter().cycle().take(60) {
        step(&mut tabbed);
        step(&mut spaced);
        let at = |view: &PagerView| view.placement.map(|p| (p.row, p.col));
        assert_eq!(at(&tabbed), at(&spaced));
        assert_eq!(drawn(&tabbed, 40, 12), drawn(&spaced, 40, 12));
    }
}

/// What is painted for a selection is what it copies: the cells of the tabs
/// it touches, all of them.
#[test]
fn a_selection_is_painted_over_the_whole_of_its_tabs() {
    let theme = Theme::default();
    let mut view = PagerView::new_plain("f", vec!["ab\tcd\te".to_owned()]);
    view.tab_stops = Some(TabStops::Line(8));
    view.full_width = true;
    view.show_line_numbers = false;
    for from in 0..17 {
        for to in from..17 {
            for block in [false, true] {
                view.begin_char_selection(0, from);
                view.extend_char_selection(0, to);
                if block {
                    view.enter_visual_block();
                }
                let buf = drawn(&view, 20, 2);
                let painted: String = (0..17)
                    .filter(|x| buf[(*x, 0)].bg != ratatui::style::Color::Reset)
                    .map(|x| buf[(x, 0)].symbol())
                    .collect();
                assert_eq!(buf[(u16::try_from(to).unwrap(), 0)].bg, theme.cursor_bg);
                let (text, ..) = view.visual_yank_text(false).expect("a selection");
                let tabs = text.matches('\t').count();
                let spaces = painted.matches(' ').count();
                let want = match tabs {
                    0 => 0,
                    2 => 12,
                    _ => 6,
                };
                assert_eq!(spaces, want, "{from} to {to}: {text:?}");
                assert_eq!(painted.replace(' ', ""), text.replace('\t', ""));
            }
        }
    }
}

/// `w` shows an arrow for a tab, in the cells it has without.
#[test]
fn an_arrow_marks_a_tab_and_moves_nothing() {
    let [mut tabbed, _] = both();
    let plain = drawn(&tabbed, 80, 12);
    tabbed.show_whitespace = true;
    let marked = drawn(&tabbed, 80, 12);
    let row = |buf: &Buffer, y: u16| -> String { (0..80).map(|x| buf[(x, y)].symbol()).collect() };
    let marks = row(&marked, 1);
    assert_eq!(marks.matches('→').count(), 2, "{marks}");
    let bare = marks.replace(['→', '$'], " ");
    assert_eq!(bare, row(&plain, 1));
}

/// So is a line taller than the screen, wherever its top row is: by rows down
/// and up, from its end and at each hit of a search.
#[test]
fn a_tall_lines_tabs_are_drawn_and_passed_as_their_spaces() {
    let words = (0..900).map(|i| format!("w{i}{}", ["\t", " ", "\t\t", ", "][i % 4]));
    let mut long = "header\t".to_owned() + &words.collect::<String>() + "end";
    // It ends where a row does, so those counted back from there part no tab.
    let columns = tabs_as_spaces(&long, TabStops::Line(8)).len();
    long += &"x".repeat(24 - columns % 24);
    let spaced = tabs_as_spaces(&long, TabStops::Line(8));
    let mut views = [long, spaced].map(|text| {
        let mut view = PagerView::new_plain("f", vec!["first".into(), text, "last".into()]);
        view.full_width = true;
        view.show_line_numbers = false;
        view
    });
    views[0].tab_stops = Some(TabStops::Line(8));
    // Rows that end at a stop part no tab.
    let (w, h) = (24, 10);
    let same = |views: &[PagerView; 2], case: &str| {
        let [tabbed, spaced] = views;
        assert_eq!(drawn(tabbed, w, h), drawn(spaced, w, h), "{case}");
        for (x, y) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
            assert_eq!(
                tabbed.hit_test(x, y),
                spaced.hit_test(x, y),
                "{case}: {x}, {y}"
            );
        }
    };
    same(&views, "at the top");
    let mut go = |case: &str, step: &dyn Fn(&mut PagerView)| {
        views.iter_mut().for_each(step);
        same(&views, case);
    };
    for i in 0..60 {
        go(&format!("{i} down"), &|v| v.scroll_by(1, h));
    }
    for i in 0..60 {
        go(&format!("{i} up"), &|v| v.scroll_by(-1, h));
    }
    go("the end", &|v| v.scroll_to_bottom(h));
    for i in 0..60 {
        go(&format!("{i} up from the end"), &|v| v.scroll_by(-1, h));
    }
    for query in ["w8", "w4\tw5", "end"] {
        views.iter_mut().for_each(|v| {
            v.begin_search();
            let query = if v.tab_stops.is_some() {
                query.to_owned()
            } else {
                query.replace('\t', &" ".repeat(2))
            };
            query.chars().for_each(|c| v.search_push_char(c));
            v.commit_search(h);
        });
        for i in 0..6 {
            // The row of a hit in a line with tabs can start at the hit.
            let (_, columns) = views[0].inside_top();
            let line = views[0].scroll;
            views[1].put_on_top((line, columns));
            same(&views, &format!("{i}: n for {query}"));
            views.iter_mut().for_each(|v| v.search_repeat(h));
        }
    }
}

/// The spaces drawn for a tab are found in a long line as in a short one, and
/// lead to the tab.
#[test]
fn spaces_drawn_for_a_tab_are_found_in_a_long_line() {
    let long = "x".repeat(3000) + "ab\tcd  ef\t\tgh";
    let mut view = PagerView::new_plain("f", vec![long]);
    view.tab_stops = Some(TabStops::Line(8));
    // "ab" is at column 3000, a multiple of 8, so its tab takes 6 cells.
    for (query, hits) in [
        ("ab      cd", vec![(3000, 3005)]),
        ("ab cd", vec![]),
        ("b\tc", vec![(3001, 3004)]),
        ("d  e", vec![(3004, 3008)]),
        (
            "  ",
            vec![(3002, 3003), (3005, 3007), (3009, 3010), (3010, 3011)],
        ),
    ] {
        let found = super::super::scroll_search::hits_in(&view.lines, query, view.tab_rule());
        let found: Vec<_> = found.iter().map(|hit| hit.bytes).collect();
        assert_eq!(found, hits, "{query:?}");
    }
}
