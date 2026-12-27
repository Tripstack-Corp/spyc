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
    view.md_fold = Some(Box::new(outline::MarkdownFold {
        lines,
        headings,
        mermaid_blocks: Vec::new(),
        folded: std::collections::BTreeSet::new(),
        marker: Style::default(),
    }));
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
