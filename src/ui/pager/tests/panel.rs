//! The outline beside the text, as drawn.

use super::*;
use crate::ui::pager::panel::{Look, NARROWEST, TEXT_KEEPS};

const PAGE: &str = "# The guide\n\nWhat this is about, in one line.\n\n\
    ## Before you start\n\nHave these at hand.\n\n\
    ### Tools you need and where they come from\n\nA few.\n\n\
    ###### As deep as it goes\n\nDeep.\n\n\
    ## Caf\u{e9} \u{6f22}\u{5b57} and `code`\n\nWide letters.\n\n\
    ## A \u{202e}hidden\u{202c} mark\n\nIt shows.\n";

/// `PAGE` laid out for a pager `width` columns wide, its outline open.
fn page(width: u16) -> PagerView {
    let theme = Theme::default();
    let look = Look {
        open: true,
        ..Look::default()
    };
    let text = width - 2 - 3 - look.width(width - 2).unwrap_or(0);
    let doc = crate::ui::markdown::render_doc(PAGE, &theme, Some(text.into()));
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
        PAGE.into(),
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
fn no_outline_in_a_pager_of_80_columns() {
    insta::assert_snapshot!(picture(&page(80), (80, 20)));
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
    assert_eq!(look(Some(200)).width(120), Some(60));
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
