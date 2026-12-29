//! What a key of the outline costs in a long file: counted in the headings and
//! kept lines looked at (`outline::looked_at`), never timed.

use super::*;
use crate::ui::markdown::Heading;
use crate::ui::markdown::outline::looked_at;

const LINES: usize = 100_000;
const HEADINGS: usize = 5_000;
const H: u16 = 40;

/// A page of `LINES` lines whose `HEADINGS` headings are of four levels.
fn long_page() -> PagerView {
    let each = LINES / HEADINGS;
    let headings: Vec<Heading> = (0..HEADINGS)
        .map(|i| Heading {
            level: u8::try_from(i % 4).unwrap() + 1,
            line: i * each,
            text: format!("Section {i}"),
        })
        .collect();
    let lines: Vec<Line<'static>> = (0..LINES)
        .map(|i| crate::ui::plain_line(format!("line {i}")))
        .collect();
    let mut view = PagerView::new_styled("long.md", lines.clone());
    view.markdown_rendered = true;
    view.alt_lines = Some(Vec::new());
    view.md_fold = Some(Box::new(outline::MarkdownFold::new(
        lines,
        headings,
        Vec::new(),
        Style::default(),
        "".into(),
        80,
    )));
    view.last_viewport_h.set(H);
    view.last_body_w.set(80);
    view
}

/// `]]` and `[[` find the heading they go to without a walk of them all.
#[test]
fn a_heading_motion_looks_at_a_few_headings() {
    let mut view = long_page();
    for place in [0, LINES / 2, LINES - 100] {
        for forward in [true, false] {
            view.scroll = place + 5;
            let looked = looked_at::during(|| assert!(view.goto_heading(forward, H)));
            assert!(looked > 0, "the look is counted");
            assert!(looked <= 64, "{looked} looked at from line {place}");
        }
    }
}

/// A fold reads the lines once; it doesn't look through the headings for each.
#[test]
fn a_fold_looks_at_each_heading_a_few_times_at_most() {
    let mut view = long_page();
    view.scroll = LINES / 2;
    let one = looked_at::during(|| assert!(view.toggle_fold(H)));
    assert!(one > 0, "the look is counted");
    assert!(one <= 4 * HEADINGS, "`za` looked at {one}");
    let all = looked_at::during(|| assert!(view.fold_all(H)));
    assert!(all <= 4 * HEADINGS, "`zM` looked at {all}");
}

/// The page, drawn once with its outline, 140 columns by `H + 2` rows.
fn drawn(open: bool) -> PagerView {
    let mut view = long_page();
    view.outline.look.open = open;
    draw(&view);
    assert_eq!(view.outline_shows(), open);
    view
}

fn draw(view: &PagerView) {
    let mut terminal = Terminal::new(TestBackend::new(160, H + 2)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, f.area(), view, &theme))
        .unwrap();
}

/// A frame looks at the entries it has rows for, wherever the reader is, and
/// reads no more of the text than one without the outline.
#[test]
fn a_frame_lays_out_the_entries_it_shows() {
    use crate::ui::pager::layout::text_read;
    let (mut with, mut without) = (drawn(true), drawn(false));
    for place in [0, LINES / 2, LINES - 100] {
        with.scroll = place;
        without.scroll = place;
        let looked = looked_at::during(|| draw(&with));
        assert!(looked >= 30, "the entries are counted: {looked}");
        assert!(looked <= 40 + 32, "{looked} looked at from line {place}");
        let read = [&with, &without].map(|view| text_read::during(|| draw(view)));
        assert!(read[0] <= read[1], "{read:?} read from line {place}");
    }
    // Near the end it looks whether that is in view: a screen more at most.
    with.scroll_to_bottom(H);
    without.scroll_to_bottom(H);
    let read = [&with, &without].map(|view| text_read::during(|| draw(view)));
    assert!(read[0] <= read[1] * 2, "{read:?} read at the end");
}

/// Neither a scroll in the text nor a move in the outline looks at more than a
/// few, and a page without headings costs nothing.
#[test]
fn a_key_beside_the_outline_looks_at_a_few_headings() {
    let mut view = drawn(true);
    type Key = fn(&mut PagerView);
    let keys: [(&str, Key); 6] = [
        ("j", |v| v.scroll_by(1, H)),
        ("G", |v| v.go_bottom(H)),
        ("k in it", |v| v.move_in_outline(-1)),
        ("G in it", |v| v.move_in_outline(isize::MAX)),
        ("g in it", |v| v.move_in_outline(isize::MIN)),
        ("Enter", |v| v.read_in_outline()),
    ];
    for (key, press) in keys {
        let looked = looked_at::during(|| press(&mut view));
        assert!(looked <= 64, "{key} looked at {looked}");
    }
    let mut plain = PagerView::new_plain("a.log", vec!["text".into(); 1000]);
    plain.outline.look.open = true;
    let looked = looked_at::during(|| {
        draw(&plain);
        plain.scroll_by(1, H);
        draw(&plain);
    });
    assert_eq!(looked, 0);
}

/// The headings are laid out once for a width, not at each frame.
#[test]
fn the_headings_are_laid_out_once_for_a_width() {
    let mut view = drawn(true);
    for width in [40, 60] {
        view.outline.look.by_hand = Some(width);
        let first = looked_at::during(|| draw(&view));
        assert!(first >= HEADINGS, "the layout is counted: {first}");
        for place in [0, LINES / 2] {
            view.scroll = place;
            let next = looked_at::during(|| draw(&view));
            assert!(next <= 40 + 32, "{next} looked at at {width}");
        }
    }
}
