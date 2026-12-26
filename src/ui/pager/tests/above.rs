//! Lines put above what a pager shows ([`PagerView::prepend`]) move nothing on
//! the screen: the frame before and the one after are the same, cell for cell.

use super::*;
use crate::ui::markdown::MermaidBlock;
use crate::ui::pager::layout::text_read;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

const W: u16 = 30;
const H: u16 = 12;

/// `n` lines named after `who`, some of them blank and some two or three rows
/// long at `W`.
fn lines(who: &str, n: usize) -> Vec<Line<'static>> {
    (0..n)
        .map(|i| match i % 7 {
            3 => Line::from(""),
            5 => Line::from(format!("{who}{i} {}", "long ".repeat(9 + i % 5))),
            _ => Line::from(format!("{who}{i} said")),
        })
        .collect()
}

/// A scrollback of 60 lines as `^a v` mounts one, drawn once.
fn scrollback() -> PagerView {
    let mut view = PagerView::new_styled("t", lines("new", 60));
    view.mount = Mount::LowerPane;
    view.show_line_numbers = false;
    frame(&view);
    view
}

fn above(view: &mut PagerView, n: usize) {
    view.prepend(lines("old", n), DisplayOnly::default(), Vec::new());
}

fn frame(view: &PagerView) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(W, H)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, f.area(), view, &theme))
        .unwrap();
    terminal.backend().buffer().clone()
}

/// The text of `buf`'s rows.
fn rows(buf: &Buffer) -> Vec<String> {
    let row = |y| (0..W).map(|x| buf[(x, y)].symbol()).collect();
    (0..H).map(row).collect()
}

/// `buf` without its last row, where a search and a selection count lines.
fn body(mut buf: Buffer) -> Buffer {
    buf.resize(ratatui::layout::Rect::new(0, 0, W, H - 1));
    buf
}

fn type_search(view: &mut PagerView, query: &str) {
    view.begin_search();
    query.chars().for_each(|c| view.search_push_char(c));
    assert!(view.commit_search(H), "{query} is there");
    frame(view);
}

#[test]
fn the_screen_stays_at_every_scroll_with_lines_wrapped_and_cut() {
    for wrap in [true, false] {
        let mut view = scrollback();
        view.wrap = wrap;
        for scroll in 0..=view.scroll_max(H) {
            let mut view = scrollback();
            view.wrap = wrap;
            view.scroll = scroll;
            let before = frame(&view);
            for n in [1, 40, 3] {
                above(&mut view, n);
                assert_eq!(frame(&view), before, "wrap {wrap}, {scroll}, {n} more");
            }
            view.scroll_by(-1, H);
            let above = match scroll {
                0 => "old0 said".to_owned(),
                _ => plain_text(&lines("new", 60)[scroll - 1]),
            };
            let top = rows(&frame(&view)).remove(0);
            assert!(above.starts_with(top.trim_end()), "{above} over {scroll}");
        }
    }
}

/// The numbers count the lines there are, so each is `n` more, beside the same
/// text: `line_count_hint` holds the gutter's width.
#[test]
fn a_line_numbers_text_stays_beside_it() {
    let mut view = scrollback();
    view.show_line_numbers = true;
    view.line_count_hint = Some(260);
    view.scroll = 20;
    let before = rows(&frame(&view));
    above(&mut view, 200);
    let after = rows(&frame(&view));
    let mut numbered = 0;
    for (before, after) in before.iter().zip(&after) {
        let ((was, text), (is, same)) = (before.split_at(4), after.split_at(4));
        assert_eq!(text, same);
        if let Ok(was) = was.trim().parse::<usize>() {
            assert_eq!(is.trim(), (was + 200).to_string());
            numbered += 1;
        }
    }
    assert!(numbered > 3, "{before:?}");
}

/// The hits keep their colours, the current one stays current, and the ones
/// among the added lines are there for `n` and `N` to reach.
#[test]
fn a_search_keeps_its_hits_and_finds_more_above() {
    let mut view = scrollback();
    view.scroll = 20;
    type_search(&mut view, "NEW2");
    let before = frame(&view);
    assert_eq!(view.status_text().as_deref(), Some("/NEW2  2/10"));

    let mut older = lines("old", 30);
    older[4] = Line::from("a new2 of old");
    older[9] = Line::from("another new2");
    view.prepend(older, DisplayOnly::default(), Vec::new());

    assert_eq!(body(frame(&view)), body(before));
    assert_eq!(view.status_text().as_deref(), Some("/NEW2  4/12"));
    for line in [30 + 2, 9, 4, 30 + 29] {
        view.search_prev(H);
        assert_eq!(view.current_match_line(), Some(line));
    }
}

/// A selection and the cursor placed for one stay on their text, and the copy
/// is the one it would have been.
#[test]
fn a_selection_being_made_keeps_its_text() {
    type Begin = fn(&mut PagerView);
    let kinds: [(&str, Begin); 5] = [
        ("lines", |v| v.enter_visual()),
        ("a block", |v| {
            v.enter_visual_block();
            v.visual_col_move(3);
        }),
        ("characters", |v| {
            v.begin_char_selection(v.scroll, 2);
            v.extend_char_selection(v.scroll, 4);
        }),
        ("a line placed", |v| v.enter_placement_line()),
        ("a cell placed", |v| {
            v.enter_placement();
            v.placement_move(0, 2, H);
        }),
    ];
    for (name, begin) in kinds {
        let made = |added: usize| {
            let mut view = scrollback();
            view.scroll = 15;
            begin(&mut view);
            view.placement_move(1, 0, H);
            view.visual_move(1, H);
            let before = frame(&view);
            if added > 0 {
                above(&mut view, added);
                assert_eq!(body(frame(&view)), body(before), "{name}");
            }
            view.placement_move(1, 0, H);
            view.commit_placement_to_visual_line();
            view.visual_move(2, H);
            view.visual_yank_text(false).expect("a selection").0
        };
        let alone = made(0);
        assert!(alone.contains("new1"), "{name}: {alone}");
        assert_eq!(made(25), alone, "{name}");
    }
}

/// Times stay beside their lines, a date line stays out of a copy, and a
/// diagram is opened from where it shows.
#[test]
fn times_date_lines_and_diagrams_stay_with_their_lines() {
    let marks = |time: &str| {
        let mut marks = DisplayOnly::default();
        marks.add_line(0);
        marks.set_time(1, time.to_owned());
        marks
    };
    let diagram = |source: &str| MermaidBlock {
        line_range: 1..3,
        source: source.to_owned(),
    };
    let mut view = scrollback();
    view.markdown_rendered = true;
    view.display_only = marks("09:00");
    view.mermaid_blocks = vec![diagram("new")];
    let before = frame(&view);
    assert!(rows(&before)[1].starts_with("09:00 new1"));

    for (time, name) in [("08:00", "older"), ("07:00", "oldest")] {
        view.prepend(lines(name, 20), marks(time), vec![diagram(name)]);
        assert_eq!(frame(&view), before);
        assert_eq!(view.visible_mermaid_block().unwrap().source, "new");
    }

    let copied = view.source_text();
    for (at, time, name) in [(0, "07:00", "oldest"), (20, "08:00", "older")] {
        assert_eq!(view.display_only.time(at + 1), Some(time));
        assert!(!copied.contains(&format!("{name}0 ")), "a date line");
        assert!(copied.contains(&format!("{name}1 ")));
        view.scroll = at;
        view.last_viewport_h.set(3);
        assert_eq!(view.visible_mermaid_block().unwrap().source, name);
    }
}

/// Each column scrolls through its own part of the lines, and the parts are cut
/// anew: the line that was first is on the top row of the column it is now in.
#[test]
fn the_first_line_stays_on_the_top_row_of_several_columns() {
    for columns in [2, 3] {
        for scroll in 0..12 {
            for n in [1, 10, 30, 200] {
                let mut view = scrollback();
                view.columns = columns;
                view.scroll = scroll;
                let first = plain_text(&view.lines[scroll]);
                if first.is_empty() {
                    continue;
                }
                let first = first.split(' ').next().unwrap();
                assert!(rows(&frame(&view))[0].starts_with(first), "premise");
                above(&mut view, n);
                let top = &rows(&frame(&view))[0];
                let shown = top.split(['│', ' ']).any(|w| w == first);
                assert!(shown, "{columns} columns, {scroll}, {n}: {first} in {top}");
            }
        }
    }
}

/// The bottom, with its end marker, stays the bottom.
#[test]
fn a_view_at_its_end_stays_there() {
    let mut view = scrollback();
    view.scroll_to_bottom(H);
    let before = frame(&view);
    assert!(rows(&before)[usize::from(H) - 1].starts_with("[EOF]"));
    above(&mut view, 50);
    assert_eq!(frame(&view), before);
    assert_eq!(view.scroll, view.scroll_max(H));
}

#[test]
fn lines_above_an_empty_view_show_from_their_first() {
    let mut view = PagerView::new_plain("t", Vec::new());
    above(&mut view, 5);
    assert_eq!((view.scroll, view.lines.len()), (0, 5));
}

/// `g` goes to the first line there is, in each mode that has a `g`, and says
/// when lines are still to come above it.
#[test]
fn the_top_is_what_has_arrived_and_says_there_is_more() {
    type Begin = fn(&mut PagerView);
    let modes: [Begin; 3] = [|_| {}, |v| v.enter_visual(), |v| v.enter_placement()];
    for begin in modes {
        let mut view = scrollback();
        view.set_more_above(true);
        view.scroll = 30;
        begin(&mut view);
        view.go_top(H);
        assert_eq!(view.scroll, 0);
        assert!(view.flash.as_deref().unwrap().contains("still loading"));

        // More arrives: the view stays, and the top is now further up.
        above(&mut view, 10);
        assert_eq!(view.scroll, 10);
        view.set_more_above(false);
        assert_eq!(view.flash, None, "it no longer holds");
        view.go_top(H);
        assert_eq!((view.scroll, view.flash.as_deref()), (0, None));
    }
}

/// 500 lines above 200,000, with a search on: the text of the 500 is read, and
/// once the view has made room no line is moved.
#[test]
fn adding_lines_costs_the_lines_added() {
    let cost = |there: usize| {
        let mut view = PagerView::new_styled("t", lines("new", there));
        type_search(&mut view, "new1");
        above(&mut view, 1);
        let added = lines("old", 500);
        let text: usize = added.iter().map(|l| plain_text(l).len()).sum();
        let room = view.lines.capacity();
        let read = text_read::during(|| view.prepend(added, DisplayOnly::default(), Vec::new()));
        assert_eq!(read, text, "above {there}");
        (read, view.lines.capacity() == room)
    };
    assert_eq!(cost(200_000), cost(2_000));
    assert!(cost(200_000).1, "no line was moved to make room");
}

/// `g` asks for the first line of all: the view goes there once that has come,
/// however many parts later, unless the user has gone elsewhere since.
#[test]
fn the_top_asked_for_early_is_gone_to_once_it_has_come() {
    type Then = fn(&mut PagerView);
    let elsewhere: [(&str, bool, Then); 5] = [
        ("stays", false, |_| {}),
        ("turns the numbers on", false, |v| v.toggle_line_numbers()),
        ("scrolls down", true, |v| v.scroll_by(1, H)),
        ("selects", true, |v| v.enter_visual()),
        ("finds a line", true, |v| type_search(v, "new0")),
    ];
    for (name, moved, then) in elsewhere {
        for part in 0..3 {
            let mut view = scrollback();
            view.set_more_above(true);
            view.scroll = 30;
            view.go_top(H);
            for landed in 0..3 {
                if landed == part {
                    then(&mut view);
                }
                above(&mut view, 10);
                assert!(view.scroll >= 10, "{name}: the screen moved too soon");
            }
            view.set_more_above(false);
            assert_eq!(view.scroll > 0, moved, "{name}: {}", view.scroll);
            // Asked once, gone to once.
            view.scroll = 25;
            view.set_more_above(false);
            assert_eq!(view.scroll, 25);
        }
    }
}

/// A selection whose end `g` took to the top goes on to the first line of all.
#[test]
fn a_selection_taken_to_the_top_goes_on_to_the_first_line() {
    let mut view = scrollback();
    view.set_more_above(true);
    view.scroll = 30;
    view.enter_visual();
    view.go_top(H);
    above(&mut view, 10);
    view.set_more_above(false);
    let selected = view.visual.expect("a selection").range();
    assert_eq!((selected, view.scroll), ((0, 40), 0));
}
