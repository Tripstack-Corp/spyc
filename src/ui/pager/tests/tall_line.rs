//! A line taller than the screen, as a minified file's one line is: every part
//! of it can be scrolled to, searched and pointed at, and none of that costs
//! more for a longer line.

use super::*;
use crate::ui::pager::layout::text_read;
use ratatui::{Terminal, backend::TestBackend};
use unicode_width::UnicodeWidthStr;

const W: u16 = 80;
const H: u16 = 24;
const SCREEN: usize = W as usize * H as usize;

/// The screen's rows, as text.
fn drawn(view: &PagerView) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(W, H)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, f.area(), view, &theme))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let row = |y| {
        let mut text = String::new();
        let mut x = 0;
        while x < W {
            let symbol = buffer[(x, y)].symbol();
            text.push_str(symbol);
            x += u16::try_from(symbol.width().max(1)).unwrap();
        }
        text
    };
    (0..H).map(row).collect()
}

/// `long` between a first and a last line, drawn once so its width is known.
fn around(long: String) -> PagerView {
    let mut view = PagerView::new_plain("min.js", vec!["header".into(), long, "end".into()]);
    view.full_width = true;
    drawn(&view);
    view
}

/// `n` words, each one its own number.
fn words(n: usize) -> String {
    let words: Vec<_> = (0..n).map(|i| format!("w{i:06} ")).collect();
    words.concat()
}

/// The text rows of a screen without their line numbers' gutter.
fn body(rows: &[String]) -> String {
    rows.iter().map(|row| &row[2..]).collect()
}

fn search(view: &mut PagerView, query: &str) -> bool {
    view.begin_search();
    query.chars().for_each(|c| view.search_push_char(c));
    view.commit_search(H)
}

/// `j` from the first line to the end marker passes every word of the line,
/// and `k` from there every word again.
#[test]
fn j_and_k_pass_every_part_of_a_line_taller_than_the_screen() {
    const WORDS: usize = 1_000;
    let mut view = around(words(WORDS));
    for (delta, ends_at) in [(1, "[EOF]"), (-1, "header")] {
        let mut seen = String::new();
        let mut steps = 0;
        loop {
            let rows = drawn(&view);
            seen.push_str(&body(&rows));
            if rows.iter().any(|row| row.contains(ends_at)) {
                break;
            }
            view.scroll_by(delta, H);
            steps += 1;
            assert!(steps < 200, "{delta}: never reaches {ends_at}: {rows:#?}");
        }
        for i in 0..WORDS {
            assert!(
                seen.contains(&format!("w{i:06}")),
                "{delta}: never shows word {i}"
            );
        }
    }
}

/// A step moves the screen by one row and changes nothing else on it.
#[test]
fn a_step_down_moves_every_row_up_by_one_and_a_step_up_takes_it_back() {
    let mut view = around(words(1_000));
    for _ in 0..5 {
        let before = drawn(&view);
        view.scroll_by(1, H);
        let after = drawn(&view);
        // The gutter's number stays on the top row, so the text is compared.
        for y in 1..usize::from(H) - 1 {
            assert_eq!(before[y + 1][2..], after[y][2..]);
        }
        view.scroll_by(-1, H);
        assert_eq!(drawn(&view), before);
        view.scroll_by(1, H);
    }
}

/// `G` shows the line's end, the line below it and the end marker.
#[test]
fn g_shows_the_end_of_a_line_taller_than_the_screen() {
    for (name, long) in [
        ("words", words(1_000)),
        ("wide", "漢字".repeat(3_000) + "w000999 "),
        ("tabs", "\tx".repeat(2_000) + "w000999 "),
        ("hidden", "ab\u{200b}".repeat(2_000) + "w000999 "),
    ] {
        let mut view = around(long);
        view.go_bottom(H);
        let rows = drawn(&view);
        assert!(rows[21].contains("w000999"), "{name}: {rows:#?}");
        assert!(rows[22].contains("end"), "{name}: {rows:#?}");
        assert!(rows[23].contains("[EOF]"), "{name}: {rows:#?}");
        view.scroll_by(1, H);
        assert_eq!(drawn(&view), rows, "{name}: there is nothing below");
        assert_eq!(view.position_indicator(H), "Bot", "{name}");
        view.scroll_by(-1, H);
        assert!(!drawn(&view).iter().any(|r| r.contains("[EOF]")), "{name}");
        view.go_top(H);
        assert!(drawn(&view)[0].contains("header"), "{name}");
    }
}

/// A search goes to the hit and not to the start of its line, and `n` to the
/// next one in the same line.
#[test]
fn a_search_shows_each_hit_in_a_line_taller_than_the_screen() {
    let long = words(1_000) + "Needle one " + &words(1_000) + "needle two " + &words(1_000);
    let mut view = around(long);
    assert!(search(&mut view, "needle"));
    let on_screen = |view: &PagerView, text: &str| body(&drawn(view)).contains(text);
    assert!(on_screen(&view, "Needle one"), "{:#?}", drawn(&view));
    view.search_repeat(H);
    assert!(on_screen(&view, "needle two"), "{:#?}", drawn(&view));
    view.search_repeat_opposite(H);
    assert!(on_screen(&view, "Needle one"), "{:#?}", drawn(&view));
}

/// The pointer names the character it is on, wherever the line is scrolled
/// to, and a drag copies what it passed over.
#[test]
fn a_drag_in_the_middle_of_a_tall_line_copies_what_is_under_it() {
    let mut view = around(words(3_000));
    assert!(search(&mut view, "w002000"));
    view.cancel_search();
    let rows = drawn(&view);
    let y = rows.iter().position(|row| row.contains("w002000")).unwrap();
    let x = rows[y].find("w002000").unwrap();
    let at = |x: usize| view.hit_test(x.try_into().unwrap(), y.try_into().unwrap());
    let (from, to) = (at(x).unwrap(), at(x + 6).unwrap());
    view.begin_char_selection(from.0, from.1);
    view.extend_char_selection(to.0, to.1);
    drawn(&view);
    let (text, _, _) = view.visual_yank_text(false).unwrap();
    assert_eq!(text, "w002000");
}

/// Wherever a line is shown from, a frame reads a few screens of it, and so
/// does a step at its end.
#[test]
fn anywhere_in_a_megabyte_line_a_frame_and_a_step_read_a_few_screens() {
    for (name, long) in [
        ("ascii", "let a = 1; ".repeat(100_000)),
        ("wide", "漢字".repeat(170_000)),
        ("tabs", "\tx".repeat(500_000)),
        ("hidden", "ab\u{200b}".repeat(200_000)),
    ] {
        let mut view = around(long);
        for at_the_end in [false, true] {
            if at_the_end {
                view.go_bottom(H);
                view.scroll_by(-1, H);
            } else {
                view.scroll_by(2, H);
            }
            assert_eq!(view.scroll, 1, "{name}: in the long line");
            let frame = text_read::during(|| {
                drawn(&view);
            });
            assert!(
                (1..=12 * SCREEN).contains(&frame),
                "{name}: a frame read {frame}, at the end: {at_the_end}"
            );
        }
        for delta in [-1, 1] {
            let step = text_read::during(|| view.scroll_by(delta, H));
            assert!(
                (1..=4 * SCREEN).contains(&step),
                "{name}: a step read {step}"
            );
        }
    }
}

/// A hit is on the screen whatever is above it: a line taller than the screen,
/// several that wrap, or the rows of its own long line.
#[test]
fn a_hit_below_wrapped_lines_is_on_the_screen() {
    let tall = words(1_000);
    let long = "word ".repeat(300);
    let (needle, after) = ("needle here".to_owned(), "after".to_owned());
    let filler = || (0..60).map(|i| format!("filler {i}"));
    for (name, lines) in [
        ("tall", vec!["top".into(), tall.clone(), needle.clone()]),
        (
            "two under",
            vec![tall.clone(), "more".into(), needle.clone()],
        ),
        (
            "long",
            vec![long.clone(), long.clone(), long.clone(), needle.clone()],
        ),
        (
            "empty",
            vec![tall, String::new(), String::new(), needle.clone()],
        ),
        ("its own", vec![long.clone(), long + &needle]),
        ("its own, wide", vec!["漢字 ".repeat(330) + &needle]),
    ] {
        for before in [0, 40] {
            let mut lines: Vec<_> = filler().take(before).chain(lines.clone()).collect();
            lines.push(after.clone());
            lines.extend(filler());
            let mut view = PagerView::new_plain("f", lines);
            view.full_width = true;
            view.show_line_numbers = false;
            drawn(&view);
            assert!(search(&mut view, "needle"));
            let mut rows = drawn(&view);
            let footer = rows.pop().unwrap();
            assert!(footer.contains("/needle"), "premise: {footer}");
            assert!(
                rows.concat().contains("needle"),
                "{name}, {before} lines before: {rows:#?}"
            );
            assert!(!rows[0].contains("needle"), "{name}: with what is above it");
        }
    }
}

/// A line of a few hundred bytes is one hit, and on a low or narrow screen it
/// can be taller than that: the place in it that matches is on the screen.
#[test]
fn a_hit_in_a_short_line_taller_than_the_screen_is_on_it() {
    let show = |view: &PagerView, (w, h): (u16, u16)| {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        let theme = Theme::default();
        terminal
            .draw(|f| super::super::render(f, f.area(), view, &theme))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        let text: String = cells.iter().map(ratatui::buffer::Cell::symbol).collect();
        text.split_whitespace().collect::<String>()
    };
    let mut off = Vec::new();
    for fill in ["word ", "漢字 ", "a\tb ", "\u{202e}x "] {
        for before in [0, 20, 60, 110] {
            let line = format!("{}Ne\u{e9}dle{}", fill.repeat(before), " and".repeat(20));
            assert!(line.len() <= 1024, "premise");
            for screen in [(24, 7), (40, 9), (16, 20)] {
                for query in ["/ne\u{e9}dle", "?ne\u{e9}dle"] {
                    let lines = vec!["top".to_owned(), line.clone(), "end".to_owned()];
                    let mut view = PagerView::new_plain("a.txt", lines);
                    view.full_width = true;
                    show(&view, screen);
                    let height = view.last_viewport_h.get();
                    if query.starts_with('?') {
                        view.begin_search_backward();
                    } else {
                        view.begin_search();
                    }
                    query.chars().skip(1).for_each(|c| view.search_push_char(c));
                    assert!(view.commit_search(height));
                    assert!(view.status_text().is_some_and(|said| said.ends_with("1/1")));
                    let drawn = show(&view, screen);
                    if !drawn.contains("Ne\u{e9}dle") {
                        off.push(format!("{fill:?} x{before} on {screen:?}, {query}"));
                    }
                }
            }
        }
    }
    assert!(off.is_empty(), "{} off the screen: {off:#?}", off.len());
}
