//! The outline beside the text, as drawn.

use super::*;
use crate::ui::pager::panel::{Look, NARROWEST, Spot, TEXT_KEEPS};
use crate::ui::{display_width, hidden};

const PAGE: &str = "# The guide\n\nWhat this is about, in one line.\n\n\
    ## Before you start\n\nHave these at hand.\n\n\
    ### Tools you need and where they come from\n\nA few.\n\n\
    ###### As deep as it goes\n\nDeep.\n\n\
    ## Caf\u{e9} \u{6f22}\u{5b57} and `code`\n\nWide letters.\n\n\
    ## A \u{202e}hidden\u{202c} mark\n\nIt shows.\n";

/// Headings longer than an outline is wide, and their texts.
const LONG: &str = "# The guide\n\ntext\n\n\
    ## 11. Where the jar keeps its files and why\n\ntext\n\n\
    ### Tools you need and where they come from\n\ntext\n\n\
    # Donaudampfschifffahrtsgesellschaft\n\ntext\n\n\
    # \u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\u{6f22}\u{5b57}\n\ntext\n\n\
    ###### Cafe\u{301} \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467} e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}\n\ntext\n\n\
    ## 3.1 The end of it, with a word more than there is room for\n\ntext\n";

/// `PAGE` laid out for a pager `width` columns wide, its outline open.
fn page(width: u16) -> PagerView {
    page_of(PAGE, width)
}

fn page_of(text_of_it: &str, width: u16) -> PagerView {
    let theme = Theme::default();
    let look = Look {
        open: true,
        ..Look::default()
    };
    let text = width - 2 - 3 - look.width(width - 2).unwrap_or(0);
    let doc = crate::ui::markdown::render_doc(text_of_it, &theme, Some(text.into()));
    let mut view = PagerView::new_styled("guide.md", doc.lines.clone());
    view.full_width = false;
    view.mount = Mount::TopPane;
    view.markdown_rendered = true;
    view.alt_lines = Some(Vec::new());
    view.outline.look = look;
    view.md_fold = Some(Box::new(outline::MarkdownFold::new(
        doc.lines,
        doc.headings,
        doc.mermaid_blocks,
        Style::default(),
        text_of_it.into(),
        text,
    )));
    view
}

fn drawn(view: &PagerView, (width, height): (u16, u16)) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let theme = Theme::default();
    terminal
        .draw(|f| super::super::render(f, f.area(), view, &theme))
        .unwrap();
    terminal.backend().buffer().clone()
}

/// A row of the outline as drawn: its text, whether all of it is marked, and
/// what a pointer on it is on.
struct Listed {
    text: String,
    marked: bool,
    spot: Option<Spot>,
}

/// The outline's rows in a pager of that size.
fn listed(view: &PagerView, size: (u16, u16)) -> Vec<Listed> {
    let buf = drawn(view, size);
    let theme = Theme::default();
    let is_edge = |x: &u16| view.outline_spot(*x, 1) == Some(Spot::Edge);
    let edge = (0..size.0).find(is_edge).expect("the outline shows");
    let columns = edge + 1..size.0 - 1;
    let row = |y| {
        let (mut text, mut skip, mut marks) = (String::new(), 0, Vec::new());
        for x in columns.clone() {
            let symbol = buf[(x, y)].symbol();
            // The second column of a wide character is a blank cell of no style.
            if skip == 0 {
                let bg = buf[(x, y)].bg;
                marks.push([theme.cursor_bg, theme.cursor_bg_dim].contains(&bg));
                text.push_str(symbol);
                skip = display_width(symbol).max(1);
            }
            skip -= 1;
        }
        let marked = marks[0];
        assert!(marks.iter().all(|m| *m == marked), "a part of {text:?}");
        Listed {
            text: text.trim_end().to_string(),
            marked,
            spot: view.outline_spot(edge + 5, y),
        }
    };
    (1..size.1 - 1).map(row).collect()
}

fn texts(rows: &[Listed]) -> Vec<&str> {
    let texts = rows.iter().map(|row| row.text.as_str());
    texts.filter(|text| !text.is_empty()).collect()
}

fn headings(view: &PagerView) -> &[crate::ui::markdown::Heading] {
    &view.md_fold.as_ref().unwrap().headings
}

/// The screen, and under it the rows whose outline is marked.
fn picture(view: &PagerView, size: (u16, u16)) -> String {
    let buf = drawn(view, size);
    let theme = Theme::default();
    let mut out = String::new();
    let mut marks = String::new();
    for y in 0..size.1 {
        let row: String = (0..size.0).map(|x| buf[(x, y)].symbol()).collect();
        out.push_str(row.trim_end());
        out.push('\n');
        for (bg, name) in [(theme.cursor_bg, "cursor"), (theme.cursor_bg_dim, "read")] {
            if buf[(size.0 - 4, y)].bg == bg {
                marks = marks + name + ": row " + &y.to_string() + "\n";
            }
        }
    }
    out + &marks
}

#[test]
fn the_outline_in_a_wide_pager() {
    insta::assert_snapshot!(picture(&page(200), (200, 20)));
}

#[test]
fn the_outline_with_the_keys_in_a_pager_of_100_columns() {
    let mut view = page(100);
    drawn(&view, (100, 12));
    view.give_outline_the_keys(true);
    view.move_in_outline(2);
    insta::assert_snapshot!(picture(&view, (100, 12)));
}

#[test]
fn the_outline_of_long_headings() {
    let mut view = page_of(LONG, 100);
    drawn(&view, (100, 24));
    view.move_in_outline(1);
    insta::assert_snapshot!(picture(&view, (100, 24)));
}

#[test]
fn no_outline_in_a_pager_of_80_columns() {
    insta::assert_snapshot!(picture(&page(80), (80, 20)));
}

/// The outline's share is 30% where nothing says otherwise. A share changes how
/// wide it is, never whether it shows.
#[test]
fn a_wider_outline_shows_in_as_many_pagers() {
    let look = |percent| Look {
        open: true,
        percent,
        by_hand: None,
    };
    let by_default = Look {
        open: true,
        ..Look::default()
    };
    assert_eq!(by_default.width(198), Some(59));
    for room in 0..400 {
        let (was, is) = (look(15).width(room), by_default.width(room));
        assert_eq!(was.is_some(), is.is_some(), "{room}");
        assert_eq!(is.is_some(), room >= TEXT_KEEPS + NARROWEST, "{room}");
        let text = is.map_or(TEXT_KEEPS, |is| room - is);
        assert!(text >= TEXT_KEEPS, "the text has {text} of {room}");
    }
}

/// A heading too long for the outline goes on in the next row, a little further
/// in or past its number.
#[test]
fn a_long_heading_wraps() {
    let view = page_of(LONG, 100);
    let rows = listed(&view, (100, 40));
    let wide = "\u{6f22}\u{5b57}";
    let expected = [
        " The guide".to_string(),
        "   11. Where the jar".to_string(),
        "       keeps its files".to_string(),
        "       and why".to_string(),
        "     Tools you need and".to_string(),
        "       where they come".to_string(),
        "       from".to_string(),
        " Donaudampfschifffahrts".to_string(),
        "   gesellschaft".to_string(),
        format!(" {}\u{6f22}", wide.repeat(5)),
        "   \u{5b57}".to_string(),
    ];
    assert_eq!(texts(&rows)[..11], expected);
}

/// All of each heading is there at any width, and a word is broken only if it
/// is too long for a row.
#[test]
fn nothing_of_a_heading_is_cut() {
    let solid = |text: &str| text.split_whitespace().collect::<String>();
    for width in 100..240 {
        for text in [LONG, PAGE] {
            let view = page_of(text, width);
            let rows = listed(&view, (width, 60));
            let whole: String = headings(&view)
                .iter()
                .map(|h| solid(&crate::ui::hidden::title(&h.text)))
                .collect();
            assert_eq!(solid(&texts(&rows).concat()), whole, "{width}");
            for word in ["Where", "files", "there", "Before"] {
                let whole = rows.iter().any(|row| row.text.contains(word));
                assert!(whole || !text.contains(word), "{word} at {width}");
            }
        }
    }
}

/// The mark is on every row of its heading and no other, and a pointer on any
/// of them is on that heading.
#[test]
fn all_rows_of_a_heading_are_its_own() {
    let mut view = page_of(LONG, 100);
    let entries = headings(&view).len();
    let rows = listed(&view, (100, 40));
    let on = |entry: usize| -> Vec<usize> {
        let spot = Some(Spot::Entry(entry));
        (0..rows.len()).filter(|y| rows[*y].spot == spot).collect()
    };
    let first_rows: Vec<Vec<usize>> = [0, 1, 2, 3, 4].map(on).to_vec();
    let expected = [
        vec![0],
        vec![1, 2, 3],
        vec![4, 5, 6],
        vec![7, 8],
        vec![9, 10],
    ];
    assert_eq!(first_rows, expected);
    let listed_rows = texts(&rows).len();
    assert_eq!(
        (0..entries).map(|e| on(e).len()).sum::<usize>(),
        listed_rows
    );
    assert_eq!(rows[listed_rows].spot, Some(Spot::Nothing));
    for entry in 0..entries {
        let now = listed(&view, (100, 40));
        let marked: Vec<usize> = (0..now.len()).filter(|y| now[*y].marked).collect();
        assert_eq!(marked, on(entry), "heading {entry}");
        view.move_in_outline(1);
    }
}

/// The marked heading shows whole wherever it fits, else from its first row.
#[test]
fn the_whole_marked_heading_is_in_view() {
    let all = listed(&page_of(LONG, 100), (100, 60));
    let count = headings(&page_of(LONG, 100)).len();
    for height in 3..20 {
        let mut view = page_of(LONG, 100);
        let down = (0..count).map(|entry| (entry, 1));
        let up = (0..count).rev().map(|entry| (entry, -1));
        for (entry, by) in down.chain(up) {
            let of_it = all.iter().filter(|r| r.spot == Some(Spot::Entry(entry)));
            let of_it: Vec<&str> = of_it.map(|row| row.text.as_str()).collect();
            let rows = listed(&view, (100, height));
            let marked: Vec<&str> = rows
                .iter()
                .filter(|r| r.marked)
                .map(|r| r.text.as_str())
                .collect();
            let fits = of_it.len().min(usize::from(height) - 2);
            assert_eq!(marked, of_it[..fits], "heading {entry}, {height} high");
            // The last step down stays on the last heading, which is next.
            view.move_in_outline(by);
        }
    }
}

/// A new width lays the list out again: the marked heading stays in view, or
/// the heading the wheel put on top.
#[test]
fn another_width_keeps_the_lists_place() {
    let heading = |i| format!("{i}. A heading that is longer than the outline is wide");
    let text: Vec<String> = (0..60)
        .map(|i| format!("# {}\n\ntext\n", heading(i)))
        .collect();
    let mut view = page_of(&text.join("\n"), 200);
    view.move_in_outline(40);
    let widths = [24, 90, 31, 24, 60];
    for width in widths {
        view.outline.look.by_hand = Some(width);
        let rows = listed(&view, (200, 12));
        let marked = rows.iter().filter(|row| row.marked);
        let marked: Vec<&str> = marked.map(|row| row.text.trim()).collect();
        assert_eq!(marked.join(" "), heading(40), "{width}");
    }
    view.outline.look.by_hand = Some(90);
    drawn(&view, (200, 12));
    view.scroll_outline(-20);
    let top = |view: &PagerView| listed(view, (200, 12))[0].spot;
    let on_top = top(&view);
    assert!(
        !listed(&view, (200, 12)).iter().any(|row| row.marked),
        "premise"
    );
    for width in widths {
        view.outline.look.by_hand = Some(width);
        assert_eq!(top(&view), on_top, "{width}");
    }
}

/// It is its share of the pager, between the least it takes and what leaves the
/// text enough, and none where that can't be.
#[test]
fn the_width_leaves_the_text_enough() {
    let look = |by_hand| Look {
        open: true,
        percent: 15,
        by_hand,
    };
    let least = TEXT_KEEPS + NARROWEST;
    assert_eq!(look(None).width(least - 1), None);
    assert_eq!(look(None).width(least), Some(NARROWEST));
    assert_eq!(look(None).width(300), Some(45));
    assert_eq!(look(None).width(u16::MAX), Some(9830));
    assert_eq!(look(Some(200)).width(120), Some(120 - TEXT_KEEPS));
    assert_eq!(look(Some(1)).width(120), Some(NARROWEST));
    assert_eq!(Look::default().width(300), None, "closed");
}

/// However few rows it has, the section being read is one of them.
#[test]
fn the_section_read_is_in_view_at_any_height() {
    for height in 3..20 {
        let mut view = page(120);
        drawn(&view, (120, height));
        for _ in 0..7 {
            assert!(
                picture(&view, (120, height)).contains("read: row"),
                "{height}"
            );
            view.move_in_outline(1);
        }
        for _ in 0..7 {
            view.move_in_outline(-1);
            assert!(
                picture(&view, (120, height)).contains("read: row"),
                "{height}"
            );
        }
    }
}

/// Laid out for any width, the page has the reader where they were: on the same
/// word or the line that holds it, in the same section, with the same folds.
#[test]
fn a_page_laid_out_again_keeps_the_place() {
    use crate::ui::pager::below::OtherSide;
    let words = "one two three four five six seven eight nine ten ".repeat(5);
    let parts: Vec<String> = (0..12)
        .map(|i| format!("## Part {i}\n\nfirst{i} {words}\n\nsecond{i} {words}\n"))
        .collect();
    let text = parts.join("\n");
    let theme = Theme::default();
    let side = |width: u16| {
        let doc = crate::ui::markdown::render_doc(&text, &theme, Some(width.into()));
        OtherSide {
            lines: doc.lines.clone(),
            mermaid_blocks: Vec::new(),
            holds_hidden: false,
            fold: Some(Box::new(outline::MarkdownFold::new(
                doc.lines,
                doc.headings,
                Vec::new(),
                Style::default(),
                text.as_str().into(),
                width,
            ))),
        }
    };
    for line in 0..40 {
        for fold in [false, true] {
            let first = side(70);
            let mut view = PagerView::new_styled("a.md", first.lines);
            view.markdown_rendered = true;
            view.alt_lines = Some(Vec::new());
            view.md_fold = first.fold;
            view.last_viewport_h.set(5);
            view.last_body_w.set(70);
            if fold {
                view.toggle_fold(5);
            }
            view.scroll = line;
            let word = |view: &PagerView| -> String {
                let below = view.lines.range(view.scroll..).map(ToString::to_string);
                below
                    .collect::<Vec<_>>()
                    .join(" ")
                    .split_whitespace()
                    .take(3)
                    .collect()
            };
            let (before, section) = (word(&view), view.section_read());
            for width in [45, 120, 70] {
                view.last_body_w.set(width);
                let (_, asked) = view.ask_for_the_width(7).expect("it no longer fits");
                assert_eq!(asked, width);
                assert!(view.ask_for_the_width(8).is_none(), "one at a time");
                assert!(view.is_laid_out_by(7) && !view.is_laid_out_by(8));
                assert!(view.lay_out_again(Some(side(width))));
                assert_eq!(view.section_read(), section, "line {line} at {width}");
                assert_eq!(
                    view.md_fold.as_ref().unwrap().folded.len(),
                    usize::from(fold)
                );
            }
            if before.contains("Part") {
                assert_eq!(word(&view), before, "line {line}, folded {fold}");
            }
        }
    }
}

/// A worker that stopped short isn't asked again for that width, and a page
/// whose user marks lines keeps them.
#[test]
fn a_page_that_cant_be_laid_out_again_stays_as_it_is() {
    let mut view = page(100);
    view.last_body_w.set(50);
    assert!(view.ask_for_the_width(1).is_some());
    assert!(!view.lay_out_again(None));
    assert!(view.ask_for_the_width(2).is_none(), "it would fail again");
    view.last_body_w.set(90);
    assert!(view.ask_for_the_width(3).is_some(), "another width may do");
    view.enter_placement();
    let lines = view.lines.clone();
    let side = crate::ui::pager::below::OtherSide {
        lines: Vec::new(),
        mermaid_blocks: Vec::new(),
        holds_hidden: false,
        fold: view.md_fold.as_ref().map(|fold| {
            Box::new(outline::MarkdownFold::new(
                Vec::new(),
                fold.headings.clone(),
                Vec::new(),
                Style::default(),
                PAGE.into(),
                90,
            ))
        }),
    };
    assert!(!view.lay_out_again(Some(side)));
    assert_eq!(view.lines, lines);
}

/// Laid out again and again with no move between, a page stays at its place: it
/// doesn't creep to the start of the paragraph.
#[test]
fn a_page_laid_out_again_and_again_stays() {
    use crate::ui::pager::below::OtherSide;
    let text = format!("# Part\n\n{}\n", "one two three four five ".repeat(80));
    let theme = Theme::default();
    let side = |width: u16| {
        let doc = crate::ui::markdown::render_doc(&text, &theme, Some(width.into()));
        OtherSide {
            lines: doc.lines.clone(),
            mermaid_blocks: Vec::new(),
            holds_hidden: false,
            fold: Some(Box::new(outline::MarkdownFold::new(
                doc.lines,
                doc.headings,
                Vec::new(),
                Style::default(),
                text.as_str().into(),
                width,
            ))),
        }
    };
    let first = side(70);
    let mut view = PagerView::new_styled("a.md", first.lines);
    view.markdown_rendered = true;
    view.alt_lines = Some(Vec::new());
    view.md_fold = first.fold;
    view.last_viewport_h.set(5);
    view.last_body_w.set(70);
    view.scroll = 15;
    for width in [45, 58, 49, 63, 44, 70] {
        view.last_body_w.set(width);
        assert!(view.ask_for_the_width(1).is_some());
        assert!(view.lay_out_again(Some(side(width))));
    }
    assert_eq!(view.scroll, 15);
}

/// The text of the entry marked in a pager of that size, all its rows.
fn marked(view: &PagerView, size: (u16, u16)) -> String {
    let rows = listed(view, size);
    let marked = rows.iter().filter(|row| row.marked);
    let texts: Vec<&str> = marked.map(|row| row.text.trim()).collect();
    texts.join(" ")
}

/// The last sections are too short to get to the top row. At the end of the
/// file the last one is marked, by keys that scroll and in the first frame of
/// another height too, and a row above the end what is on the top row again.
#[test]
fn at_the_end_the_last_heading_is_marked() {
    let last = "A <U+202E>hidden<U+202C> mark";
    for height in 6..18 {
        let size = (120, height);
        let mut view = page(120);
        assert_eq!(marked(&view, size), "The guide", "{height}");
        let rows = view.last_viewport_h.get();
        view.scroll_to_bottom(rows);
        assert_eq!(marked(&view, size), last, "{height}");
        assert_eq!(view.position_indicator(rows), "Bot", "{height}");

        view.scroll_by(-1, rows);
        let on_top = view.section_at_the_top().unwrap();
        let on_top = hidden::title(&headings(&view)[on_top].text);
        assert_eq!(marked(&view, size), on_top, "{height}");
        view.scroll_by(1, rows);
        assert_eq!(marked(&view, size), last, "{height}, back at the end");
    }
    let mut view = page(120);
    drawn(&view, (120, 10));
    view.scroll_to_bottom(view.last_viewport_h.get());
    view.scroll_by(-2, 8);
    assert_ne!(marked(&view, (120, 10)), last, "premise");
    assert_eq!(marked(&view, (120, 12)), last, "two rows more show the end");
}

/// `]]` near the end leaves the last heading below the top row. Once the
/// window is lower, that heading is below the screen, and the outline marks
/// the section on the top row instead (#2812).
#[test]
fn a_heading_gone_to_is_not_marked_once_a_lower_window_hides_it() {
    let parts: Vec<String> = (1..=8)
        .map(|i| format!("## Part {i}\n\n{}", "line\n\n".repeat(4)))
        .collect();
    let parts = parts.concat();
    let mut view = page_of(&format!("# Top\n\nintro\n\n{parts}"), 120);
    let tall = (120, 24);
    drawn(&view, tall);
    let rows = view.last_viewport_h.get();
    while view.goto_heading(true, rows) {}
    assert_eq!(marked(&view, tall), "Part 8", "premise");
    let low = (120, 8);
    drawn(&view, low);
    let on_top = view.section_at_the_top().expect("a section on top");
    let on_top = hidden::title(&headings(&view)[on_top].text);
    assert_ne!(on_top, "Part 8", "premise: the top row is above it");
    assert_eq!(marked(&view, low), on_top);
}

/// A page that is all in view is at its top.
#[test]
fn a_page_all_in_view_marks_its_first_heading() {
    let mut view = page(120);
    assert_eq!(marked(&view, (120, 40)), "The guide");
    view.scroll_to_bottom(view.last_viewport_h.get());
    assert_eq!(marked(&view, (120, 40)), "The guide");
}

/// What is marked at the end is what the keys go on from.
#[test]
fn the_keys_go_on_from_the_heading_marked_at_the_end() {
    let size = (120, 12);
    let at_the_end = || {
        let mut view = page(120);
        drawn(&view, size);
        view.scroll_to_bottom(view.last_viewport_h.get());
        view
    };
    let before = "Caf\u{e9} \u{6f22}\u{5b57} and `code`";
    let mut view = at_the_end();
    view.move_in_outline(-1);
    assert_eq!(marked(&view, size), before);

    let mut view = at_the_end();
    assert!(!view.goto_heading(true, 10), "none after the last");
    assert!(view.goto_heading(false, 10));
    assert_eq!(marked(&view, size), before);

    let mut view = at_the_end();
    assert!(view.toggle_fold(10));
    let folded = &view.md_fold.as_ref().unwrap().folded;
    assert_eq!(folded.iter().collect::<Vec<_>>(), [&5]);
}

/// The last heading, hidden in a fold: the fold is marked.
#[test]
fn at_the_end_a_fold_is_marked_for_the_headings_it_hides() {
    let text = format!(
        "{}# Last\n\ntext\n\n## In it\n\nmore\n",
        "word\n\n".repeat(20)
    );
    let mut view = page_of(&text, 120);
    drawn(&view, (120, 10));
    let rows = view.last_viewport_h.get();
    view.go_to_section(0);
    assert!(view.toggle_fold(rows));
    view.scroll_by(-5, rows);
    view.scroll_to_bottom(rows);
    assert_eq!(marked(&view, (120, 10)), "Last");
}

/// With no outline beside it, `za` folds the section at the top of the view.
#[test]
fn with_no_outline_the_end_is_read_from_the_top_row() {
    let mut view = page(120);
    view.outline.look.open = false;
    drawn(&view, (120, 14));
    view.scroll_to_bottom(view.last_viewport_h.get());
    assert!(view.section_at_the_top() < Some(5), "premise");
    assert_eq!(view.section_read(), view.section_at_the_top());
}

/// A file with lines put in above the heading last gone to marks the section
/// that is on the top row now.
#[test]
fn a_changed_file_marks_what_is_on_the_top_row() {
    let laid_out = |text: &str| {
        let doc = crate::ui::markdown::render_doc(text, &Theme::default(), Some(100));
        let mut view = PagerView::new_styled("a.md", doc.lines.clone());
        view.markdown_rendered = true;
        view.alt_lines = Some(Vec::new());
        view.md_fold = Some(Box::new(outline::MarkdownFold::new(
            doc.lines,
            doc.headings,
            Vec::new(),
            Style::default(),
            text.into(),
            100,
        )));
        view.last_viewport_h.set(5);
        view
    };
    let body = "text\n\n".repeat(30);
    let mut old = laid_out(&format!("# One\n\n{body}# Two\n\n{body}"));
    assert!(old.goto_heading(true, 5));
    assert_eq!(old.section_read(), Some(1), "premise");
    let mut new = laid_out(&format!("# One\n\n{body}{body}# Two\n\n{body}"));
    new.go_on_from(&old);
    assert_eq!(new.section_read(), Some(0));
}
