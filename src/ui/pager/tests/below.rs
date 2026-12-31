//! Lines that arrive below: where the view goes once they are in, and what a
//! change of its lines does to what it holds of them.

use super::*;
use crate::ui::pager::below::{Copied, OtherSide};

const H: u16 = 20;

fn lines(from: usize, n: usize) -> Vec<Line<'static>> {
    let text = |i| Line::from(format!("line {i}"));
    (from..from + n).map(text).collect()
}

/// A loading view with its first 100 lines in, `side` still to come if asked.
fn loading(side: bool) -> PagerView {
    let mut view = PagerView::new_styled("big", Vec::new());
    view.last_viewport_h.set(H);
    view.last_body_w.set(80);
    view.start_loading(1, side);
    view.append(lines(0, 100), false);
    view
}

fn other(n: usize) -> OtherSide {
    OtherSide {
        lines: lines(5000, n),
        mermaid_blocks: Vec::new(),
        fold: None,
        holds_hidden: false,
    }
}

fn first_text(view: &PagerView) -> String {
    view.lines[view.scroll].to_string()
}

/// `:N` on one of the last lines in puts it on top once there is a screen
/// below it, as it does in a file that is all there.
#[test]
fn a_line_near_the_end_so_far_is_the_top_one_once_more_is_in() {
    for line in [95, 100, 150] {
        let mut view = loading(false);
        view.jump_to_line(line);
        view.append(lines(100, 400), false);
        view.no_more_below();
        assert_eq!(view.scroll, line);
    }
}

/// The place a file was left at is a line of the side it opens on.
#[test]
fn the_place_it_was_left_at_waits_for_the_side_that_is_shown() {
    let mut view = loading(true);
    view.open_at(300);
    view.append(lines(100, 400), false);
    view.no_more_below();
    assert_eq!((view.scroll, view.reading_line()), (0, 300));
    view.add_other_side(other(900));
    assert!(view.markdown_rendered);
    assert_eq!(first_text(&view), "line 5300");
}

/// A user who asked for a place on the side then shown keeps that side.
#[test]
fn the_other_side_never_takes_the_place_of_one_the_user_moved_on() {
    let moves: [fn(&mut PagerView); 5] = [
        |view| view.go_bottom(H),
        |view| view.jump_to_line(200),
        |view| view.scroll_by(3, H),
        PagerView::enter_visual,
        PagerView::enter_placement,
    ];
    for (i, go) in moves.into_iter().enumerate() {
        let mut view = loading(true);
        go(&mut view);
        view.append(lines(100, 400), false);
        view.no_more_below();
        let at = view.scroll;
        assert_eq!(i == 0, at > 400, "{i}: `G` goes on to the end");
        view.add_other_side(other(900));
        assert!(!view.markdown_rendered, "{i}");
        assert_eq!(view.scroll, at, "{i}");
        assert!(view.toggle_markdown(), "{i}: `m` has it");
    }
}

/// Nothing the user does at the top is followed by a jump to the old place.
#[test]
fn a_user_who_did_something_is_not_taken_to_the_old_place() {
    let acts: [fn(&mut PagerView); 5] = [
        |view| {
            view.scroll_by(1, H);
            view.scroll_by(-1, H);
        },
        |view| view.go_top(H),
        |view| view.jump_to_line(0),
        PagerView::enter_visual,
        |view| {
            view.begin_search();
            view.search_push_char('7');
            assert!(view.commit_search(H));
        },
    ];
    for (i, act) in acts.into_iter().enumerate() {
        let mut view = loading(false);
        view.open_at(300);
        act(&mut view);
        view.append(lines(100, 400), false);
        view.no_more_below();
        assert!(view.scroll < 100, "{i}: at {}", view.scroll);
    }
}

/// The last line in may be the start of a longer one, so a selection with it
/// can't be copied yet; one above it can.
#[test]
fn a_selection_with_the_last_line_in_waits() {
    for (last, waits) in [(98, false), (99, true)] {
        let mut view = loading(false);
        view.enter_visual();
        view.visual_jump_to(last, H);
        assert_eq!(view.copy_waits(Copied::Selection).is_some(), waits);
        view.no_more_below();
        assert!(view.copy_waits(Copied::Selection).is_none());
        let due = waits.then_some(Copied::Selection);
        assert_eq!(view.copy_due.map(|copy| copy.what), due);
    }
}

/// A search's hits follow the lines: more below, a last line that was only a
/// start, and the other side's own.
#[test]
fn a_search_goes_on_in_the_lines_that_arrive() {
    let mut view = loading(false);
    view.append(vec![Line::from("a needle, and the start of a nee")], false);
    view.begin_search();
    "needle".chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(H));
    view.append(
        vec![Line::from("a needle, and the start of a needle")],
        true,
    );
    view.append(vec![Line::from("needle")], false);
    let Search::Active { matches, .. } = &view.search else {
        panic!("a search is on");
    };
    let at: Vec<_> = matches.iter().map(|hit| hit.line).collect();
    // Line 100 has two, each a hit.
    assert_eq!(at, [100, 100, 101]);
}

/// Hits and the place in a tall line name bytes, and those of other text can
/// fall inside a character.
#[test]
fn other_text_under_a_search_and_a_place_in_a_line_is_drawn() {
    let theme = Theme::default();
    let draw = |view: &PagerView| {
        let backend = ratatui::backend::TestBackend::new(40, 10);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| super::super::render(f, f.area(), view, &theme))
            .unwrap();
    };
    let source = format!("*a* ab {}", "é".repeat(2000));
    let rendered = format!("a ab {}", "é".repeat(2000));
    let mut view = PagerView::new_plain("a.md", vec![source]);
    view.alt_lines = Some(vec![Line::from(rendered)]);
    draw(&view);
    view.begin_search();
    "ab".chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(8));
    view.toggle_markdown();
    draw(&view);
    let Search::Active { matches, .. } = &view.search else {
        panic!("the search is on in the other side");
    };
    assert_eq!(matches.get(0).map(|hit| hit.bytes), Some((2, 4)));

    // Now deep in the line, and its text is replaced as a task's output is.
    view.toggle_markdown();
    view.scroll_by(30, 8);
    assert!(view.top_place().1 > 0);
    for text in ["x".repeat(9000), "漢".repeat(3000), "short".into()] {
        view.lines = vec![Line::from(text)].into();
        view.clamp_state_to_lines();
        draw(&view);
        view.search_next(8);
        view.scroll_by(-1, 8);
        draw(&view);
    }
}

/// A file read again keeps the reader's place in its one long line.
#[test]
fn a_file_read_again_is_shown_from_the_same_place_in_a_tall_line() {
    let new = || PagerView::new_plain("min.js", vec!["ab ".repeat(9000)]);
    let mut old = new();
    old.last_viewport_h.set(H);
    old.last_body_w.set(80);
    old.scroll_by(50, H);
    let at = old.top_place();
    assert!(at.1 > 0);
    let mut view = new();
    view.go_on_from(&old);
    view.last_body_w.set(80);
    assert_eq!(view.top_place(), at);
}

/// `V` and `^v` place a cursor where the user is, so a `G` before them no
/// longer takes the view to the end.
#[test]
fn a_cursor_placed_after_g_keeps_the_view_where_it_is() {
    for place in [
        PagerView::enter_placement_line as fn(&mut PagerView),
        PagerView::enter_placement,
    ] {
        let mut view = loading(false);
        view.go_bottom(H);
        place(&mut view);
        let (at, row) = (view.scroll, view.placement.unwrap().row);
        view.append(lines(100, 400), false);
        view.no_more_below();
        assert_eq!((view.scroll, view.placement.unwrap().row), (at, row));
    }
}

/// The place in a tall line counts characters for a selection: those of the
/// text that is there now.
#[test]
fn a_press_in_a_tall_line_finds_its_character_once_the_text_changed() {
    let mut view = PagerView::new_plain("out", vec!["ab".repeat(3000)]);
    view.show_line_numbers = false;
    let draw = |view: &PagerView| {
        let backend = ratatui::backend::TestBackend::new(40, 10);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|f| super::super::render(f, f.area(), view, &Theme::default()))
            .unwrap();
    };
    draw(&view);
    view.scroll_by(5, view.last_viewport_h.get());
    let (_, byte) = view.top_place();
    assert!(byte > 0 && byte % 2 == 0, "premise: {byte}");
    view.lines = vec![Line::from("\u{e9}".repeat(3000))].into();
    view.clamp_state_to_lines();
    draw(&view);
    assert_eq!(view.top_place(), (0, byte), "premise");
    let area = view.last_content_area.get();
    assert_eq!(view.hit_test(area.x, area.y), Some((0, byte / 2)));
}
