//! A scroll step reads one screen of text, however long the file or a line of
//! it is. Counted in text read (`layout::text_read`), never timed.

use super::*;
use crate::ui::pager::layout::text_read;
use ratatui::{Terminal, backend::TestBackend};

const W: u16 = 80;
const H: u16 = 24;
const SCREEN: usize = W as usize * H as usize;

/// What drawing `view` over the whole of a `W` by `H` screen reads.
fn read_by_a_draw(view: &PagerView) -> usize {
    let mut terminal = Terminal::new(TestBackend::new(W, H)).unwrap();
    let theme = Theme::default();
    text_read::during(|| {
        terminal
            .draw(|f| super::super::render(f, f.area(), view, &theme))
            .unwrap();
    })
}

/// A header, `long` and a last line, drawn once, so its width is known.
fn drawn_view(long: String) -> PagerView {
    let mut view = PagerView::new_plain("min.js", vec!["header".into(), long, "end".into()]);
    view.full_width = true;
    read_by_a_draw(&view);
    view
}

/// One step reads the screen once: the bottom and whether the end marker has a
/// row come out of the same walk.
#[test]
fn a_scroll_step_measures_one_screen_once() {
    let mut huge = drawn_view("x".repeat(1_000_000));
    let mut plain = PagerView::new_plain("plain", vec!["y".repeat(60); 1_000]);
    plain.full_width = true;
    read_by_a_draw(&plain);
    let cases: [(&str, &mut PagerView); 2] = [("1 MB line", &mut huge), ("plain", &mut plain)];
    for (name, view) in cases {
        for delta in [1, -1] {
            let read = text_read::during(|| view.scroll_by(delta, H));
            assert!(read > 0, "{name}: the walk is counted");
            assert!(read <= SCREEN, "{name}: a step of {delta} read {read}");
        }
        // The title bar's position is as cheap.
        let read = text_read::during(|| {
            view.position_indicator(H);
        });
        assert!(read <= SCREEN, "{name}: the position read {read}");
    }
}

/// A frame reads a few screens of a 1 MB line, whatever is laid over it. A
/// wide character is three bytes, so the bound is in bytes of a full screen.
#[test]
fn a_frame_reads_a_few_screens_of_a_megabyte_line() {
    let most = 12 * SCREEN;
    let ascii = || "let a = 1; ".repeat(100_000);
    type Set = fn(&mut PagerView);
    let setups: [(&str, String, Set); 9] = [
        ("wrapped", ascii(), |_| {}),
        ("cut at the edge", ascii(), |v| v.wrap = false),
        ("bordered", ascii(), |v| v.full_width = false),
        ("wide characters", "漢字".repeat(170_000), |_| {}),
        ("tabs", "\tx".repeat(500_000), |_| {}),
        ("hidden characters", "ab\u{200b}".repeat(200_000), |_| {}),
        ("whitespace marked", ascii(), |v| v.show_whitespace = true),
        ("a search hit", ascii(), |v| {
            v.begin_search();
            "let a".chars().for_each(|c| v.search_push_char(c));
            assert!(v.commit_search(H));
        }),
        ("selected", ascii(), |v| {
            v.begin_char_selection(0, 1);
            v.extend_char_selection(2, 1);
        }),
    ];
    for (name, long, set) in setups {
        let mut view = drawn_view(long);
        set(&mut view);
        for scroll in [0, 1] {
            view.scroll = scroll;
            let read = read_by_a_draw(&view);
            assert!(read > 0, "{name}: the draw is counted");
            assert!(read <= most, "{name}: a frame at {scroll} read {read}");
        }
    }
}

/// So does finding the character under the pointer, or following a cursor.
#[test]
fn a_pointer_and_a_cursor_read_one_screen_of_a_megabyte_line() {
    let mut view = drawn_view("x".repeat(1_000_000));
    let row = 10;
    let mut hit = None;
    let read = text_read::during(|| hit = view.hit_test(5, row));
    let gutter = 2;
    let col = (usize::from(row) - 1) * usize::from(W - gutter) + usize::from(5 - gutter);
    assert_eq!(hit, Some((1, col)));
    assert!(read <= 2 * SCREEN, "the pointer read {read}");

    view.enter_visual();
    let read = text_read::during(|| view.visual_jump_to(2, H));
    assert_eq!(
        view.scroll, 2,
        "the last line is only reached past the long one"
    );
    assert!(read <= 2 * SCREEN, "the cursor read {read}");
}

/// A line of hidden characters, whose marks a step and the pointer count,
/// costs them screens too, and not the line.
#[test]
fn a_step_and_a_pointer_read_a_few_screens_of_hidden_characters() {
    let mut view = drawn_view("ab\u{200b}".repeat(200_000));
    let step = text_read::during(|| view.scroll_by(1, H));
    view.scroll = 0;
    let mut hit = None;
    let pointer = text_read::during(|| hit = view.hit_test(5, 10));
    assert!(matches!(hit, Some((1, _))), "{hit:?}");
    for (what, read) in [("a step", step), ("the pointer", pointer)] {
        assert!(read > 0 && read <= 12 * SCREEN, "{what} read {read}");
    }
}
